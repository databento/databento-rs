//! Lower-level live interfaces exposed for those who want more customization or
//! control.
//!
//! As these are not part of the primary live API, they are less documented and
//! subject to change without warning.

use std::{
    borrow::Cow,
    collections::HashMap,
    fmt::{Debug, Display},
};

use dbn::{Compression, SType, Schema};
use hex::ToHex;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
use tracing::{debug, error, instrument};

use crate::{ApiKey, Error, USER_AGENT};

use super::{SlowReaderBehavior, Subscription, Unsubscription};

/// Returns the host and port for the live gateway for the given dataset.
///
/// Performs no validation on `dataset`.
pub fn determine_gateway(dataset: &str) -> String {
    const DEFAULT_PORT: u16 = 13_000;

    let dataset_subdomain: String = dataset.replace('.', "-").to_ascii_lowercase();
    format!("{dataset_subdomain}.lsg.databento.com:{DEFAULT_PORT}")
}

/// The core live API protocol.
pub struct Protocol<W> {
    sender: W,
}

impl<W> Protocol<W>
where
    W: AsyncWriteExt + Unpin,
{
    /// Creates a new instance of the live API protocol that will send raw API messages
    /// to `sender`.
    pub fn new(sender: W) -> Self {
        Self { sender }
    }

    /// Conducts CRAM authentication with the live gateway. Returns the session ID.
    ///
    /// # Errors
    /// This function returns an error if the gateway fails to respond or the authentication
    /// request is rejected.
    ///
    /// # Cancel safety
    /// This method is not cancellation safe. If this method is used in a
    /// [`tokio::select!`] statement and another branch completes first, the
    /// authentication may have been only partially sent, resulting in the gateway
    /// rejecting the authentication and closing the connection.
    #[instrument(skip(self, recver, key, options))]
    pub async fn authenticate<R>(
        &mut self,
        recver: &mut R,
        key: &ApiKey,
        dataset: &str,
        options: SessionOptions<'_>,
    ) -> crate::Result<String>
    where
        R: AsyncBufReadExt + Unpin,
    {
        let mut greeting = String::new();
        // Greeting
        recver.read_line(&mut greeting).await?;
        greeting.pop(); // remove newline

        debug!(greeting);
        let mut response = String::new();
        // Challenge
        recver.read_line(&mut response).await?;
        response.pop(); // remove newline

        // Parse challenge
        let challenge = Challenge::parse(&response).inspect_err(|_| {
            error!(?response, "No CRAM challenge in response from gateway");
        })?;
        debug!(%challenge, "Received CRAM challenge");

        // Send CRAM reply/auth request
        let auth_req = AuthRequest::new(key, dataset, &challenge, options);
        debug!(?auth_req, "Sending CRAM reply");
        self.sender.write_all(auth_req.as_bytes()).await?;

        response.clear();
        recver.read_line(&mut response).await?;
        if response.is_empty() {
            error!("Received empty auth response");
        } else {
            debug!(
                auth_resp = &response[..response.len() - 1],
                "Received auth response"
            );
        }
        response.pop(); // remove newline

        let auth_resp = AuthResponse::parse(&response)?;
        Ok(auth_resp
            .session_id()
            .map(ToOwned::to_owned)
            .unwrap_or_default())
    }

    /// Sends one or more subscription messages for `sub` depending on the number of symbols.
    ///
    /// # Errors
    /// This function returns an error if it's unable to communicate with the gateway.
    ///
    /// # Cancel safety
    /// This method is not cancellation safe. If this method is used in a
    /// [`tokio::select!`] statement and another branch completes first, the subscription
    /// may have been partially sent, resulting in the gateway rejecting the
    /// subscription, sending an error, and closing the connection.
    pub async fn subscribe(&mut self, sub: &Subscription) -> crate::Result<()> {
        let Subscription {
            schema,
            stype_in,
            start,
            use_snapshot,
            ..
        } = &sub;

        if *use_snapshot && start.is_some() {
            return Err(Error::BadArgument {
                param_name: "use_snapshot",
                desc: "cannot request snapshot with start time".to_owned(),
            });
        }
        let start_nanos = sub.start.as_ref().map(|start| start.unix_timestamp_nanos());

        let symbol_chunks = sub.symbols.to_chunked_api_string();
        let last_chunk_idx = last_chunk_idx(&symbol_chunks)?;
        for (i, sym_str) in symbol_chunks.into_iter().enumerate() {
            let sub_req = SubRequest::new(
                *schema,
                *stype_in,
                start_nanos,
                *use_snapshot,
                sub.id,
                &sym_str,
                i == last_chunk_idx,
            );
            debug!(?sub_req, "Sending subscription request");
            self.sender.write_all(sub_req.as_bytes()).await?;
        }
        Ok(())
    }

    /// Sends one or more unsubscribe messages for `unsub` depending on the number of
    /// symbols.
    ///
    /// # Errors
    /// This function returns an error if it's unable to communicate with the gateway.
    ///
    /// # Cancel safety
    /// This method is not cancellation safe. If this method is used in a
    /// [`tokio::select!`] statement and another branch completes first, the
    /// unsubscription may have been partially sent, resulting in the gateway rejecting
    /// it, sending an error, and closing the connection.
    pub async fn unsubscribe(&mut self, unsub: &Unsubscription) -> crate::Result<()> {
        let symbol_chunks = unsub.symbols.to_chunked_api_string();
        let last_chunk_idx = last_chunk_idx(&symbol_chunks)?;
        for (i, sym_str) in symbol_chunks.into_iter().enumerate() {
            let unsub_req =
                UnsubRequest::new(unsub.schema, unsub.stype_in, &sym_str, i == last_chunk_idx);
            debug!(?unsub_req, "Sending unsubscribe request");
            self.sender.write_all(unsub_req.as_bytes()).await?;
        }
        Ok(())
    }

    /// Sends a start session message to the live gateway.
    ///
    /// # Errors
    /// This function returns an error if it's unable to communicate with
    /// the gateway.
    ///
    /// # Cancel safety
    /// This method is not cancellation safe. If this method is used in a
    /// [`tokio::select!`] statement and another branch completes first, the live
    /// gateway may only receive a partial message, resulting in it sending an error and
    /// closing the connection.
    pub async fn start_session(&mut self) -> crate::Result<()> {
        Ok(self.sender.write_all(StartRequest.as_bytes()).await?)
    }

    /// Shuts down the inner writer.
    ///
    /// # Errors
    /// This function returns an error if the shut down did not complete successfully.
    pub async fn shutdown(&mut self) -> crate::Result<()> {
        Ok(self.sender.shutdown().await?)
    }

    /// Consumes the protocol instance and returns the inner sender.
    pub fn into_inner(self) -> W {
        self.sender
    }
}

/// A challenge request from the live gateway.
///
/// See the [raw API documentation](https://databento.com/docs/api-reference-live/gateway-control-messages/challenge-request?live=raw)
/// for more information.
#[derive(Debug, Clone)]
pub struct Challenge<'a>(&'a str);

impl<'a> Challenge<'a> {
    /// Parses a challenge request from the given raw response.
    ///
    /// # Errors
    /// Returns an error if the response does not begin with "cram=".
    // Can't use `FromStr` with lifetime
    pub fn parse(response: &'a str) -> crate::Result<Self> {
        if let Some(challenge) = response.strip_prefix("cram=") {
            Ok(Self(challenge))
        } else {
            Err(Error::internal(
                "no CRAM challenge in response from gateway",
            ))
        }
    }
}

impl Display for Challenge<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Optional configuration options for live sessions sent on authentication requests.
#[derive(Clone, Debug)]
pub struct SessionOptions<'a> {
    /// The compression mode for the session.
    pub compression: Compression,
    /// Whether to `ts_out` should be appended to each record.
    pub send_ts_out: bool,
    /// The heartbeat interval in seconds.
    pub heartbeat_interval_s: Option<i64>,
    /// Extension string to append to the user agent.
    pub user_agent_ext: Option<&'a str>,
    /// The behavior of the gateway when the client falls behind real time.
    pub slow_reader_behavior: Option<SlowReaderBehavior>,
}

impl Default for SessionOptions<'_> {
    fn default() -> Self {
        Self {
            compression: Compression::None,
            send_ts_out: false,
            heartbeat_interval_s: None,
            user_agent_ext: None,
            slow_reader_behavior: None,
        }
    }
}

/// Parses a pipe-delimited string of key=value pairs into an iterator.
fn parse_kv_pairs(s: &str) -> impl Iterator<Item = (&str, &str)> {
    s.split('|').filter_map(|kvp| kvp.split_once('='))
}

/// Returns the index of the last symbol chunk, or an error if there are no chunks.
/// An empty symbol list would otherwise underflow `len() - 1` and leave the
/// subscription unsent while the client records it as sent.
fn last_chunk_idx(symbol_chunks: &[String]) -> crate::Result<usize> {
    symbol_chunks.len().checked_sub(1).ok_or_else(|| {
        Error::bad_arg(
            "symbols",
            "must contain at least one symbol to subscribe to",
        )
    })
}

/// A raw API message to be sent to the live gateway.
pub trait RawApiMsg {
    /// Returns the request as a string slice.
    fn as_str(&self) -> &str;

    /// Returns the request as a byte slice.
    fn as_bytes(&self) -> &[u8] {
        self.as_str().as_bytes()
    }
}

/// An authentication request to be sent to the live gateway.
///
/// See the [raw API documentation](https://databento.com/docs/api-reference-live/client-control-messages/authentication-request?live=raw)
/// for more information.
#[derive(Clone)]
pub struct AuthRequest(String);

impl AuthRequest {
    /// Creates the raw API authentication request message from the given parameters.
    pub fn new(
        key: &ApiKey,
        dataset: &str,
        challenge: &Challenge,
        options: SessionOptions,
    ) -> Self {
        let challenge_key = format!("{challenge}|{}", key.0);
        let mut hasher = Sha256::new();
        hasher.update(challenge_key.as_bytes());
        let hashed = hasher.finalize();
        let bucket_id = key.bucket_id();
        let encoded_response = hashed.encode_hex::<String>();
        let send_ts_out = options.send_ts_out as u8;
        let user_agent: Cow<'_, str> = match options.user_agent_ext {
            Some(ext) => Cow::Owned(format!("{} {ext}", *USER_AGENT)),
            None => Cow::Borrowed(&USER_AGENT),
        };
        let mut req = format!(
            "auth={encoded_response}-{bucket_id}|dataset={dataset}|encoding=dbn|compression={compression}|ts_out={send_ts_out}|client={user_agent}",
            compression = options.compression,
        );
        if let Some(heartbeat_interval_s) = options.heartbeat_interval_s {
            req = format!("{req}|heartbeat_interval_s={heartbeat_interval_s}");
        }
        if let Some(slow_reader_behavior) = options.slow_reader_behavior {
            req = format!("{req}|slow_reader_behavior={slow_reader_behavior}");
        }
        req.push('\n');
        Self(req)
    }
}

impl RawApiMsg for AuthRequest {
    fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl Debug for AuthRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Should never be empty
        write!(f, "{}", &self.0[..self.0.len() - 1])
    }
}

/// An authentication response from the live gateway.
///
/// See the [raw API documentation](https://databento.com/docs/api-reference-live/gateway-control-messages/authentication-response?live=raw)
/// for more information.
pub struct AuthResponse<'a>(HashMap<&'a str, &'a str>);

impl<'a> AuthResponse<'a> {
    /// Parses a challenge request from the given raw response.
    ///
    /// # Errors
    /// Returns an error if the response does not begin with "cram=".
    // Can't use `FromStr` with lifetime
    pub fn parse(response: &'a str) -> crate::Result<Self> {
        let auth_keys: HashMap<&'a str, &'a str> = parse_kv_pairs(response).collect();
        // Lack of success key also indicates something went wrong
        if auth_keys.get("success").map(|v| *v != "1").unwrap_or(true) {
            return Err(Error::Auth(
                auth_keys
                    .get("error")
                    .map(|msg| (*msg).to_owned())
                    .unwrap_or_else(|| response.to_owned()),
            ));
        }
        Ok(Self(auth_keys))
    }

    /// Returns the session ID if present or `None`.
    pub fn session_id(&self) -> Option<&str> {
        self.0.get("session_id").copied()
    }

    /// Returns a reference to the key-value pairs.
    pub fn get_ref(&self) -> &HashMap<&'a str, &'a str> {
        &self.0
    }
}

/// A subscription request to be sent to the live gateway.
///
/// See the [raw API documentation](https://databento.com/docs/api-reference-live/client-control-messages/subscription-request?live=raw)
/// for more information.
#[derive(Clone)]
pub struct SubRequest(String);

impl SubRequest {
    /// Creates the raw API authentication request message from the given parameters.
    /// `symbols` is expected to already be a valid length, such as from
    /// [`Symbols::to_chunked_api_string()`](crate::Symbols::to_chunked_api_string).
    pub fn new(
        schema: Schema,
        stype_in: SType,
        start_nanos: Option<i128>,
        use_snapshot: bool,
        id: Option<u32>,
        symbols: &str,
        is_last: bool,
    ) -> Self {
        let use_snapshot = use_snapshot as u8;
        let is_last = is_last as u8;
        let mut args = format!(
            "schema={schema}|stype_in={stype_in}|symbols={symbols}|snapshot={use_snapshot}|is_last={is_last}"
        );

        if let Some(start) = start_nanos {
            args = format!("{args}|start={start}");
        }
        if let Some(id) = id {
            args = format!("{args}|id={id}");
        }
        args.push('\n');
        Self(args)
    }
}

impl RawApiMsg for SubRequest {
    fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl Debug for SubRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Should never be empty
        write!(f, "{}", &self.0[..self.0.len() - 1])
    }
}

/// An unsubscribe request to be sent to the live gateway.
#[derive(Clone)]
pub struct UnsubRequest(String);

impl UnsubRequest {
    /// Creates the raw API unsubscribe request message from the given parameters.
    /// `symbols` is expected to already be a valid length, such as from
    /// [`Symbols::to_chunked_api_string()`](crate::Symbols::to_chunked_api_string).
    pub fn new(schema: Schema, stype_in: SType, symbols: &str, is_last: bool) -> Self {
        let is_last = is_last as u8;
        Self(format!(
            "unsubscribe|schema={schema}|stype_in={stype_in}|symbols={symbols}|is_last={is_last}\n"
        ))
    }
}

impl RawApiMsg for UnsubRequest {
    fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl Debug for UnsubRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Should never be empty
        write!(f, "{}", &self.0[..self.0.len() - 1])
    }
}

/// A request to begin the session to be sent to the live gateway.
///
/// See the [raw API documentation](https://databento.com/docs/api-reference-live/client-control-messages/session-start?live=raw)
/// for more information.
#[derive(Debug, Clone, Copy)]
pub struct StartRequest;

impl RawApiMsg for StartRequest {
    fn as_str(&self) -> &str {
        "start_session\n"
    }
}

#[cfg(test)]
mod tests {
    use dbn::Schema;

    use super::*;
    use crate::live::{Subscription, Unsubscription};

    #[tokio::test]
    async fn subscribe_rejects_empty_symbols() {
        let mut sent = Vec::new();
        let mut protocol = Protocol::new(&mut sent);
        let sub = Subscription::builder()
            .symbols(Vec::<String>::new())
            .schema(Schema::Trades)
            .build();
        let err = protocol.subscribe(&sub).await.unwrap_err();
        assert!(
            matches!(
                err,
                Error::BadArgument {
                    param_name: "symbols",
                    ..
                }
            ),
            "{err:?}"
        );
        assert!(sent.is_empty(), "no subscription request should be written");
    }

    #[tokio::test]
    async fn unsubscribe_rejects_empty_symbols() {
        let mut sent = Vec::new();
        let mut protocol = Protocol::new(&mut sent);
        let unsub = Unsubscription::builder()
            .symbols(Vec::<u32>::new())
            .schema(Schema::Trades)
            .build();
        let err = protocol.unsubscribe(&unsub).await.unwrap_err();
        assert!(
            matches!(
                err,
                Error::BadArgument {
                    param_name: "symbols",
                    ..
                }
            ),
            "{err:?}"
        );
        assert!(
            sent.is_empty(),
            "no unsubscription request should be written"
        );
    }

    #[tokio::test]
    async fn last_subscription_chunk_is_marked() {
        let mut sent = Vec::new();
        let mut protocol = Protocol::new(&mut sent);
        let symbols = (0..501).collect::<Vec<_>>();
        let sub = Subscription::builder()
            .symbols(symbols)
            .schema(Schema::Trades)
            .build();
        protocol.subscribe(&sub).await.unwrap();
        let sent = String::from_utf8(sent).unwrap();
        let lines = sent.lines().collect::<Vec<_>>();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("is_last=0"), "{}", lines[0]);
        assert!(lines[1].contains("is_last=1"), "{}", lines[1]);
    }
}
