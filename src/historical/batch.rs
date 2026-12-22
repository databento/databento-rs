//! The historical batch download API.

use std::{
    cmp::Ordering,
    collections::HashMap,
    fmt::{self, Write},
    num::NonZeroU64,
    path::{Path, PathBuf},
    str::FromStr,
};

use dbn::{Compression, Encoding, SType, Schema};
use futures::StreamExt;
use hex::ToHex;
use reqwest::{RequestBuilder, StatusCode};
use serde::{de, Deserialize, Deserializer};
use sha2::{Digest, Sha256};
use time::OffsetDateTime;
use tokio::{
    fs::File,
    io::{AsyncReadExt, BufWriter},
};
use tracing::{debug, error, info, info_span, instrument, warn, Instrument};

use crate::{
    deserialize::{deserialize_date_time, deserialize_opt_date_time},
    historical::{check_http_error, AddToForm, Limit, ReqwestForm},
    Error, Symbols,
};

use super::{handle_response, DateTimeRange};

/// A client for the batch group of Historical API endpoints.
#[derive(Debug)]
pub struct BatchClient<'a> {
    pub(crate) inner: &'a mut super::Client,
}

struct SplitSize(Option<NonZeroU64>);
impl AddToForm<SplitSize> for ReqwestForm {
    fn add_to_form(mut self, SplitSize(split_size): &SplitSize) -> Self {
        if let Some(split_size) = split_size {
            self.push(("split_size", split_size.to_string()));
        }
        self
    }
}

impl AddToForm<SplitDuration> for ReqwestForm {
    fn add_to_form(mut self, split_duration: &SplitDuration) -> Self {
        self.push(("split_duration", split_duration.to_string()));
        self
    }
}

impl BatchClient<'_> {
    /// Submits a new batch job and returns a description and identifiers for the job.
    ///
    /// <div class="warning">
    /// Calling this method will incur a cost.
    /// </div>
    ///
    /// # Errors
    /// This function returns an error when it fails to communicate with the Databento API
    /// or the API indicates there's an issue with the request.
    #[instrument(name = "batch.submit_job")]
    pub async fn submit_job(&mut self, params: &SubmitJobParams) -> crate::Result<BatchJob> {
        let form = vec![
            ("dataset", params.dataset.to_string()),
            ("schema", params.schema.to_string()),
            ("encoding", params.encoding.to_string()),
            ("compression", params.compression.to_string()),
            ("pretty_px", params.pretty_px.to_string()),
            ("pretty_ts", params.pretty_ts.to_string()),
            (
                "map_symbols",
                params
                    .map_symbols
                    .unwrap_or(params.encoding != Encoding::Dbn)
                    .to_string(),
            ),
            ("split_symbols", params.split_symbols.to_string()),
            ("delivery", params.delivery.to_string()),
            ("stype_in", params.stype_in.to_string()),
            ("stype_out", params.stype_out.to_string()),
            ("symbols", params.symbols.to_api_string()),
        ]
        .add_to_form(&params.date_time_range)
        .add_to_form(&Limit(params.limit))
        .add_to_form(&SplitSize(params.split_size))
        .add_to_form(&params.split_duration);
        let builder = self.post("submit_job")?.form(&form);
        let resp = builder.send().await?;
        handle_response(resp).await
    }

    /// Lists previous batch jobs with filtering by `params`. Returns the short form
    /// of each job, which contains only the job ID, state, and received timestamp.
    ///
    /// Use [`get_job_details()`](Self::get_job_details) to fetch the complete
    /// details of an individual job.
    ///
    /// # Errors
    /// This function returns an error when it fails to communicate with the Databento API
    /// or the API indicates there's an issue with the request.
    #[instrument(name = "batch.list_jobs")]
    pub async fn list_jobs(
        &mut self,
        params: &ListJobsParams,
    ) -> crate::Result<Vec<BatchJobShort>> {
        let mut builder = self.get("list_jobs")?;
        if let Some(ref states) = params.states {
            let states_str = states.iter().fold(String::new(), |mut acc, s| {
                if acc.is_empty() {
                    s.as_str().to_owned()
                } else {
                    write!(acc, ",{}", s.as_str()).unwrap();
                    acc
                }
            });
            builder = builder.query(&[("states", states_str)]);
        }
        if let Some(ref since) = params.since {
            builder = builder.query(&[("since", &since.unix_timestamp_nanos().to_string())]);
        }
        let resp = builder.send().await?;
        handle_response(resp).await
    }

    /// Gets the details of a batch job with ID `job_id`.
    ///
    /// # Errors
    /// This function returns an error when it fails to communicate with the Databento API
    /// or the API indicates there's an issue with the request.
    #[instrument(name = "batch.get_job_details")]
    pub async fn get_job_details(&mut self, job_id: &str) -> crate::Result<BatchJob> {
        let resp = self
            .get("get_job_details")?
            .query(&[("job_id", job_id)])
            .send()
            .await?;
        handle_response(resp).await
    }

    /// Lists all files associated with the batch job with ID `job_id`.
    ///
    /// # Errors
    /// This function returns an error when it fails to communicate with the Databento API
    /// or the API indicates there's an issue with the request.
    #[instrument(name = "batch.list_files")]
    pub async fn list_files(&mut self, job_id: &str) -> crate::Result<Vec<BatchFileDesc>> {
        let resp = self
            .get("list_files")?
            .query(&[("job_id", job_id)])
            .send()
            .await?;
        handle_response(resp).await
    }

    /// Downloads the file specified in `params` or all files associated with the job ID.
    ///
    /// # Errors
    /// This function returns an error when it fails to communicate with the Databento API
    /// or the API indicates there's an issue with the request. It will also return an
    /// error if it encounters an issue downloading a file.
    #[instrument(name = "batch.download")]
    pub async fn download(&mut self, params: &DownloadParams) -> crate::Result<Vec<PathBuf>> {
        let job_dir = params.output_dir.join(&params.job_id);
        if job_dir.exists() {
            if !job_dir.is_dir() {
                return Err(Error::bad_arg(
                    "output_dir",
                    "exists but is not a directory",
                ));
            }
        } else {
            tokio::fs::create_dir_all(&job_dir).await?;
        }
        let job_files = self.list_files(&params.job_id).await?;
        if let Some(filename_to_download) = params.filename_to_download.as_ref() {
            let Some(file_desc) = job_files
                .iter()
                .find(|file| file.filename == *filename_to_download)
            else {
                return Err(Error::bad_arg(
                    "filename_to_download",
                    "not found for batch job",
                ));
            };
            let output_path = job_dir.join(filename_to_download);
            let https_url = file_desc
                .urls
                .get("https")
                .ok_or_else(|| Error::internal("Missing https URL for batch file"))?;
            self.download_file(https_url, &output_path, &file_desc.hash, file_desc.size)
                .await?;
            Ok(vec![output_path])
        } else {
            let mut paths = Vec::with_capacity(job_files.len());
            for file_desc in job_files.iter() {
                let output_path = params
                    .output_dir
                    .join(&params.job_id)
                    .join(&file_desc.filename);
                let https_url = file_desc
                    .urls
                    .get("https")
                    .ok_or_else(|| Error::internal("Missing https URL for batch file"))?;
                self.download_file(https_url, &output_path, &file_desc.hash, file_desc.size)
                    .await?;
                paths.push(output_path);
            }
            Ok(paths)
        }
    }

    #[instrument(name = "batch.download_file")]
    async fn download_file(
        &mut self,
        url: &str,
        path: &Path,
        hash: &str,
        exp_size: u64,
    ) -> crate::Result<()> {
        const MAX_RETRIES: usize = 5;
        let url = reqwest::Url::parse(url)
            .map_err(|e| Error::internal(format!("Unable to parse URL: {e:?}")))?;

        let Some((hash_algo, exp_hash_hex)) = hash.split_once(':') else {
            return Err(Error::internal("Unexpected hash string format {hash:?}"));
        };

        let span = info_span!("BatchDownload", %url, path=%path.display());
        async move {
            let mut retries = 0;
            'retry: loop {
                let mut req = self.inner.get_with_url(&url);
                let range = match Self::check_if_exists(path, exp_size).await? {
                    Header::Skip => break,
                    Header::Range(range) => range,
                };
                if let Some((key, val)) = &range {
                    req = req.header(*key, val);
                }
                let resp = check_http_error(req.send().await?).await?;
                let is_resume = range.is_some() && resp.status() == StatusCode::PARTIAL_CONTENT;
                if range.is_some() && !is_resume {
                    warn!(
                        status = %resp.status(),
                        "Restarting download, expected HTTP 206 for a range request"
                    );
                }
                let mut stream = resp.bytes_stream();
                info!("Downloading file");
                let mut output = BufWriter::new(
                    tokio::fs::OpenOptions::new()
                        .create(true)
                        .write(true)
                        .append(is_resume)
                        .truncate(!is_resume)
                        .open(path)
                        .await?,
                );
                while let Some(chunk) = stream.next().await {
                    let chunk = match chunk {
                        Ok(chunk) => chunk,
                        Err(err) if retries < MAX_RETRIES => {
                            retries += 1;
                            error!(?err, retries, "Retrying download");
                            continue 'retry;
                        }
                        Err(err) => {
                            return Err(crate::Error::from(err));
                        }
                    };
                    if retries > 0 {
                        retries = 0;
                        info!("Resumed download");
                    }
                    tokio::io::copy(&mut chunk.as_ref(), &mut output).await?;
                }
                debug!("Completed download");
                break;
            }
            Self::verify_hash(path, hash_algo, exp_hash_hex).await
        }
        .instrument(span)
        .await
    }

    async fn check_if_exists(path: &Path, exp_size: u64) -> crate::Result<Header> {
        let Ok(metadata) = tokio::fs::metadata(path).await else {
            return Ok(Header::Range(None));
        };
        let actual_size = metadata.len();
        match actual_size.cmp(&exp_size) {
            Ordering::Less => {
                debug!(
                    prev_downloaded_bytes = actual_size,
                    total_bytes = exp_size,
                    "Found existing file, resuming download"
                );
            }
            Ordering::Equal => {
                debug!("Skipping download as file already exists and matches expected size");
                return Ok(Header::Skip);
            }
            Ordering::Greater => {
                return Err(crate::Error::Io(std::io::Error::other(format!(
                                    "Batch file {} already exists with size {actual_size} which is larger than expected size {exp_size}",
                                    path.file_name().unwrap().display(),
                                ))));
            }
        }
        Ok(Header::Range(Some((
            "Range",
            format!("bytes={}-", metadata.len()),
        ))))
    }

    async fn verify_hash(path: &Path, hash_algo: &str, exp_hash_hex: &str) -> crate::Result<()> {
        if hash_algo != "sha256" {
            warn!(
                hash_algo,
                "Skipping checksum with unsupported hash algorithm"
            );
            return Ok(());
        }
        let mut hasher = Sha256::new();
        let mut buf = vec![0; 1 << 23];
        let mut file = File::open(path).await?;
        loop {
            let read_size = file.read(&mut buf).await?;
            if read_size == 0 {
                break;
            }
            hasher.update(&buf[..read_size]);
        }
        let hash_hex = hasher.finalize().encode_hex::<String>();
        if hash_hex != exp_hash_hex {
            warn!(
                hash_hex,
                exp_hash_hex, "Downloaded file failed checksum verification"
            );
        } else {
            debug!("Successfully verified checksum");
        }
        Ok(())
    }

    const PATH_PREFIX: &'static str = "batch";

    fn get(&mut self, slug: &str) -> crate::Result<RequestBuilder> {
        self.inner.get(&format!("{}.{slug}", Self::PATH_PREFIX))
    }

    fn post(&mut self, slug: &str) -> crate::Result<RequestBuilder> {
        self.inner.post(&format!("{}.{slug}", Self::PATH_PREFIX))
    }
}

/// The duration of time at which batch files will be split.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SplitDuration {
    /// One file per day.
    #[default]
    Day,
    /// One file per week. A week starts on Sunday UTC.
    Week,
    /// One file per month.
    Month,
    /// One file per year.
    Year,
    /// No time-based splitting.
    None,
}

/// How the batch job will be delivered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Delivery {
    /// Via download from the Databento portal.
    #[default]
    Download,
}

/// The state of a batch job.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobState {
    /// The job has been queued for processing.
    Queued,
    /// The job has begun processing.
    Processing,
    /// The job has finished processing and is ready for delivery.
    Done,
    /// The job is no longer available.
    Expired,
}

/// The parameters for [`BatchClient::submit_job()`]. Use [`SubmitJobParams::builder()`] to
/// get a builder type with all the preset defaults.
#[derive(Debug, Clone, bon::Builder, PartialEq, Eq)]
pub struct SubmitJobParams {
    /// The dataset code.
    #[builder(with = |d: impl ToString| d.to_string())]
    pub dataset: String,
    /// The symbols to filter for.
    #[builder(into)]
    pub symbols: Symbols,
    /// The data record schema.
    pub schema: Schema,
    /// The request range with an inclusive start and an exclusive end.
    ///
    /// Filters on `ts_recv` if it exists in the schema, otherwise `ts_event`.
    #[builder(into)]
    pub date_time_range: DateTimeRange,
    /// The data encoding. Defaults to [`Dbn`](Encoding::Dbn).
    #[builder(default = Encoding::Dbn)]
    pub encoding: Encoding,
    /// The data compression mode. Defaults to [`Zstd`](Compression::Zstd).
    #[builder(default = Compression::Zstd)]
    pub compression: Compression,
    /// If `true`, prices will be formatted to the correct scale (using the fixed-
    /// precision scalar 1e-9). Only valid for [`Encoding::Csv`] and [`Encoding::Json`].
    #[builder(default)]
    pub pretty_px: bool,
    /// If `true`, timestamps will be formatted as ISO 8601 strings. Only valid for
    /// [`Encoding::Csv`] and [`Encoding::Json`].
    #[builder(default)]
    pub pretty_ts: bool,
    /// If `true`, a symbol field will be included with each text-encoded
    /// record. Defaults to `true` for [`Encoding::Csv`] and [`Encoding::Json`] encodings
    /// when `None`, and `false` for [`Encoding::Dbn`].
    pub map_symbols: Option<bool>,
    /// If `true`, files will be split by raw symbol. Cannot be requested with [`Symbols::All`].
    #[builder(default)]
    pub split_symbols: bool,
    /// The maximum time duration before batched data is split into multiple
    /// files.
    ///
    /// [`None`](SplitDuration::None) means the data will not be split by time. Defaults
    /// to [`Day`](SplitDuration::Day).
    #[builder(default)]
    pub split_duration: SplitDuration,
    /// The optional maximum size (in bytes) of each batched data file before being split.
    /// Must be an integer between 1e9 and 10e9 inclusive (1GB - 10GB). Defaults to `None`.
    pub split_size: Option<NonZeroU64>,
    /// The delivery mechanism for the batched data files once processed.
    /// Only [`Download`](Delivery::Download) is supported at this time.
    #[builder(default)]
    pub delivery: Delivery,
    /// The symbology type of the input `symbols`. Defaults to
    /// [`RawSymbol`](dbn::enums::SType::RawSymbol).
    #[builder(default = SType::RawSymbol)]
    pub stype_in: SType,
    /// The symbology type of the output `symbols`. Defaults to
    /// [`InstrumentId`](dbn::enums::SType::InstrumentId).
    ///
    /// Must be a valid symbology combination with [`stype_in`](Self::stype_in).
    /// See [symbology combinations](https://databento.com/docs/conventions/symbology#supported-symbology-combinations).
    #[builder(default = SType::InstrumentId)]
    pub stype_out: SType,
    /// The optional maximum number of records to return. Defaults to no limit.
    pub limit: Option<NonZeroU64>,
}

/// The description of a submitted batch job.
#[derive(Debug, Clone, Deserialize)]
pub struct BatchJob {
    /// The unique job ID.
    pub id: String,
    /// The user ID of the user who submitted the job.
    pub user_id: Option<String>,
    /// The cost of the job in US dollars. Will be `None` until the job is processed.
    pub cost_usd: Option<f64>,
    /// The dataset code.
    pub dataset: String,
    /// The list of symbols specified in the request.
    pub symbols: Symbols,
    /// The symbology type of the input `symbols`.
    pub stype_in: SType,
    /// The symbology type of the output `symbols`.
    pub stype_out: SType,
    /// The data record schema.
    pub schema: Schema,
    /// The inclusive start of the request range.
    #[serde(deserialize_with = "deserialize_date_time")]
    pub start: OffsetDateTime,
    /// The exclusive end of the request range.
    #[serde(deserialize_with = "deserialize_date_time")]
    pub end: OffsetDateTime,
    /// The maximum number of records to return.
    pub limit: Option<NonZeroU64>,
    /// The data encoding.
    pub encoding: Encoding,
    /// The data compression mode.
    #[serde(deserialize_with = "deserialize_compression")]
    pub compression: Compression,
    /// If prices are formatted to the correct scale (using the fixed-precision scalar 1e-9).
    pub pretty_px: bool,
    /// If timestamps are formatted as ISO 8601 strings.
    pub pretty_ts: bool,
    /// If a symbol field is included with each text-encoded record.
    pub map_symbols: bool,
    /// If files are split by raw symbol.
    pub split_symbols: bool,
    /// The maximum time interval for an individual file before splitting into multiple
    /// files.
    pub split_duration: SplitDuration,
    /// The maximum size for an individual file before splitting into multiple files.
    pub split_size: Option<NonZeroU64>,
    /// The delivery mechanism of the batch data.
    pub delivery: Delivery,
    /// The number of data records (`None` until the job is processed).
    pub record_count: Option<u64>,
    /// The size of the raw binary data used to process the batch job (used for billing purposes).
    pub billed_size: Option<u64>,
    /// The total size of the result of the batch job after splitting and compression.
    pub actual_size: Option<u64>,
    /// The total size of the result of the batch job after any packaging (including metadata).
    pub package_size: Option<u64>,
    /// The current status of the batch job.
    pub state: JobState,
    /// The timestamp of when Databento received the batch job.
    #[serde(deserialize_with = "deserialize_date_time")]
    pub ts_received: OffsetDateTime,
    /// The timestamp of when the batch job was queued.
    #[serde(deserialize_with = "deserialize_opt_date_time")]
    pub ts_queued: Option<OffsetDateTime>,
    /// The timestamp of when the batch job began processing.
    #[serde(deserialize_with = "deserialize_opt_date_time")]
    pub ts_process_start: Option<OffsetDateTime>,
    /// The timestamp of when the batch job finished processing.
    #[serde(deserialize_with = "deserialize_opt_date_time")]
    pub ts_process_done: Option<OffsetDateTime>,
    /// The timestamp of when the batch job will expire from the Download center.
    #[serde(deserialize_with = "deserialize_opt_date_time")]
    pub ts_expiration: Option<OffsetDateTime>,
    /// The progress percentage of the batch job (0-100). `None` for jobs that
    /// were just submitted.
    #[serde(default)]
    pub progress: Option<u8>,
}

/// The short-form description of a batch job, as returned by
/// [`BatchClient::list_jobs()`]. Use
/// [`BatchClient::get_job_details()`] to fetch the complete [`BatchJob`]
/// details of an individual job.
#[derive(Debug, Clone, Deserialize)]
pub struct BatchJobShort {
    /// The unique job ID.
    pub id: String,
    /// The current status of the batch job.
    pub state: JobState,
    /// The timestamp of when Databento received the batch job.
    #[serde(deserialize_with = "deserialize_date_time")]
    pub ts_received: OffsetDateTime,
}

/// The parameters for [`BatchClient::list_jobs()`]. Use [`ListJobsParams::builder()`] to
/// get a builder type with all the preset defaults.
#[derive(Debug, Clone, Default, bon::Builder, PartialEq, Eq)]
pub struct ListJobsParams {
    /// The optional filter for job states. If `None`, defaults to all except `Expired`.
    pub states: Option<Vec<JobState>>,
    /// The optional filter for timestamp submitted (will not include jobs prior to
    /// this time).
    pub since: Option<OffsetDateTime>,
}

/// The file details for a batch job.
#[derive(Debug, Clone, Deserialize)]
pub struct BatchFileDesc {
    /// The file name.
    pub filename: String,
    /// The size of the file in bytes.
    pub size: u64,
    /// The SHA256 hash of the file.
    pub hash: String,
    /// A map of download protocol to URL.
    pub urls: HashMap<String, String>,
}

/// The parameters for [`BatchClient::download()`]. Use [`DownloadParams::builder()`] to
/// get a builder type with all the preset defaults.
#[derive(Debug, Clone, bon::Builder, PartialEq, Eq)]
pub struct DownloadParams {
    /// The directory to download the file(s) to.
    #[builder(into)]
    pub output_dir: PathBuf,
    /// The batch job identifier.
    #[builder(with = |id: impl ToString| id.to_string())]
    pub job_id: String,
    /// `None` means all files associated with the job will be downloaded.
    #[builder(with = |f: impl ToString| f.to_string())]
    pub filename_to_download: Option<String>,
}

impl SplitDuration {
    /// Converts the enum to its `str` representation.
    pub const fn as_str(&self) -> &'static str {
        match self {
            SplitDuration::Day => "day",
            SplitDuration::Week => "week",
            SplitDuration::Month => "month",
            SplitDuration::Year => "year",
            SplitDuration::None => "none",
        }
    }
}

impl fmt::Display for SplitDuration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for SplitDuration {
    type Err = crate::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "day" => Ok(SplitDuration::Day),
            "week" => Ok(SplitDuration::Week),
            "month" => Ok(SplitDuration::Month),
            "year" => Ok(SplitDuration::Year),
            "none" => Ok(SplitDuration::None),
            _ => Err(crate::Error::bad_arg(
                "s",
                format!(
                    "{s} does not correspond with any {} variant",
                    std::any::type_name::<Self>()
                ),
            )),
        }
    }
}

impl<'de> Deserialize<'de> for SplitDuration {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let opt = Option::<String>::deserialize(deserializer)?;
        match opt {
            Some(str) => FromStr::from_str(&str).map_err(de::Error::custom),
            // The API returns `null` instead of `"none"` for no time-based splitting
            None => Ok(SplitDuration::None),
        }
    }
}

impl Delivery {
    /// Converts the enum to its `str` representation.
    pub const fn as_str(&self) -> &'static str {
        match self {
            Delivery::Download => "download",
        }
    }
}

impl fmt::Display for Delivery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Delivery {
    type Err = crate::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "download" => Ok(Delivery::Download),
            _ => Err(crate::Error::bad_arg(
                "s",
                format!(
                    "{s} does not correspond with any {} variant",
                    std::any::type_name::<Self>()
                ),
            )),
        }
    }
}

impl<'de> Deserialize<'de> for Delivery {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let str = String::deserialize(deserializer)?;
        FromStr::from_str(&str).map_err(de::Error::custom)
    }
}

impl JobState {
    /// Converts the enum to its `str` representation.
    pub const fn as_str(&self) -> &'static str {
        match self {
            JobState::Queued => "queued",
            JobState::Processing => "processing",
            JobState::Done => "done",
            JobState::Expired => "expired",
        }
    }
}

impl fmt::Display for JobState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for JobState {
    type Err = crate::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "queued" => Ok(JobState::Queued),
            "processing" => Ok(JobState::Processing),
            "done" => Ok(JobState::Done),
            "expired" => Ok(JobState::Expired),
            _ => Err(crate::Error::bad_arg(
                "s",
                format!(
                    "{s} does not correspond with any {} variant",
                    std::any::type_name::<Self>()
                ),
            )),
        }
    }
}

impl<'de> Deserialize<'de> for JobState {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let str = String::deserialize(deserializer)?;
        FromStr::from_str(&str).map_err(de::Error::custom)
    }
}

// Handles Compression::None being serialized as null in JSON
fn deserialize_compression<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Compression, D::Error> {
    let opt = Option::<Compression>::deserialize(deserializer)?;
    Ok(opt.unwrap_or(Compression::None))
}

enum Header {
    Skip,
    Range(Option<(&'static str, String)>),
}

#[cfg(test)]
mod tests {
    use dbn::Dataset;
    use reqwest::StatusCode;
    use rstest::rstest;
    use serde_json::json;
    use time::macros::datetime;
    use wiremock::{
        matchers::{basic_auth, header, method, path, query_param, query_param_is_missing},
        Mock, MockServer, ResponseTemplate,
    };

    use super::*;
    use crate::{
        body_contains,
        historical::test_infra::{client, API_KEY},
        historical::API_VERSION,
    };

    #[tokio::test]
    async fn test_submit_job() -> crate::Result<()> {
        const START: time::OffsetDateTime = datetime!(2023 - 06 - 14 00:00 UTC);
        const END: time::OffsetDateTime = datetime!(2023 - 06 - 17 00:00 UTC);
        const SCHEMA: Schema = Schema::Trades;

        let mock_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(basic_auth(API_KEY, ""))
            .and(path(format!("/v{API_VERSION}/batch.submit_job")))
            .and(body_contains("dataset", "XNAS.ITCH"))
            .and(body_contains("schema", "trades"))
            .and(body_contains("symbols", "TSLA"))
            .and(body_contains(
                "start",
                START.unix_timestamp_nanos().to_string(),
            ))
            .and(body_contains("encoding", "dbn"))
            .and(body_contains("compression", "zstd"))
            .and(body_contains("map_symbols", "false"))
            .and(body_contains("end", END.unix_timestamp_nanos().to_string()))
            // // default
            .and(body_contains("stype_in", "raw_symbol"))
            .and(body_contains("stype_out", "instrument_id"))
            .respond_with(
                ResponseTemplate::new(StatusCode::OK.as_u16()).set_body_json(json!({
                    "id": "123",
                    "user_id": "test_user",
                    "cost_usd": 10.50,
                    "dataset": "XNAS.ITCH",
                    "symbols": ["TSLA"],
                    "stype_in": "raw_symbol",
                    "stype_out": "instrument_id",
                    "schema": SCHEMA.as_str(),
                    "start": "2023-06-14T00:00:00.000000000Z",
                    "end": "2023-06-17 00:00:00.000000+00:00",
                    "limit": null,
                    "encoding": "dbn",
                    "compression": "zstd",
                    "pretty_px": false,
                    "pretty_ts": false,
                    "map_symbols": false,
                    "split_symbols": false,
                    "split_duration": "day",
                    "split_size": null,
                    "delivery": "download",
                    "state": "queued",
                     "ts_received": "2023-07-19T23:00:04.095538123Z",
                     "ts_queued": null,
                     "ts_process_start": null,
                     "ts_process_done": null,
                     "ts_expiration": null
                })),
            )
            .mount(&mock_server)
            .await;
        let mut target = client(&mock_server);
        let job_desc = target
            .batch()
            .submit_job(
                &SubmitJobParams::builder()
                    .dataset(dbn::Dataset::XnasItch)
                    .schema(SCHEMA)
                    .symbols("TSLA")
                    .date_time_range(START..END)
                    .build(),
            )
            .await?;
        assert_eq!(job_desc.dataset, dbn::Dataset::XnasItch.as_str());
        Ok(())
    }

    #[tokio::test]
    async fn test_submit_job_param_map_symbols() -> crate::Result<()> {
        const START: time::OffsetDateTime = datetime!(2023 - 06 - 14 00:00 UTC);
        const END: time::OffsetDateTime = datetime!(2023 - 06 - 17 00:00 UTC);

        // When not explicitly set, map_symbols is None (resolved at request time
        // based on encoding)
        let params = SubmitJobParams::builder()
            .dataset(Dataset::GlbxMdp3)
            .encoding(Encoding::Dbn)
            .symbols("ESM5")
            .schema(Schema::Mbo)
            .date_time_range(START..END)
            .build();
        assert_eq!(params.encoding, Encoding::Dbn);
        assert!(params.map_symbols.is_none());

        let params = SubmitJobParams::builder()
            .dataset(Dataset::GlbxMdp3)
            .encoding(Encoding::Csv)
            .symbols("ESM5")
            .schema(Schema::Mbo)
            .date_time_range(START..END)
            .build();
        assert_eq!(params.encoding, Encoding::Csv);
        assert!(params.map_symbols.is_none());

        // When explicitly set, map_symbols preserves the value
        let params = SubmitJobParams::builder()
            .dataset(Dataset::GlbxMdp3)
            .encoding(Encoding::Json)
            .symbols("ESM5")
            .schema(Schema::Mbo)
            .date_time_range(START..END)
            .map_symbols(false)
            .build();
        assert_eq!(params.encoding, Encoding::Json);
        assert_eq!(params.map_symbols, Some(false));

        Ok(())
    }

    #[tokio::test]
    async fn test_list_jobs() -> crate::Result<()> {
        let mock_server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(basic_auth(API_KEY, ""))
            .and(path(format!("/v{API_VERSION}/batch.list_jobs")))
            .and(query_param_is_missing("short"))
            .and(query_param_is_missing("states"))
            .and(query_param_is_missing("since"))
            .respond_with(
                ResponseTemplate::new(StatusCode::OK.as_u16()).set_body_json(json!([{
                    "id": "123",
                    "state": "processing",
                    "ts_received": "2023-07-19 23:00:04.095538+00:00"
                },
                {
                    "id": "XNAS-20250602-5KM3HL5BUW",
                    "state": "done",
                    "ts_received": "2025-06-02T15:51:19.251582000Z"
                }])),
            )
            .mount(&mock_server)
            .await;
        let mut target = client(&mock_server);
        let job_descs = target.batch().list_jobs(&ListJobsParams::default()).await?;
        assert_eq!(job_descs.len(), 2);
        let job_desc = &job_descs[0];
        assert_eq!(job_desc.id, "123");
        assert_eq!(job_desc.state, JobState::Processing);
        assert_eq!(
            job_desc.ts_received,
            datetime!(2023-07-19 23:00:04.095538 UTC)
        );
        let job_desc = &job_descs[1];
        assert_eq!(job_desc.id, "XNAS-20250602-5KM3HL5BUW");
        assert_eq!(job_desc.state, JobState::Done);
        assert_eq!(
            job_desc.ts_received,
            datetime!(2025-06-02 15:51:19.251582000 UTC)
        );

        Ok(())
    }

    #[tokio::test]
    async fn test_get_job_details() -> crate::Result<()> {
        const SCHEMA: Schema = Schema::Trades;
        const JOB_ID: &str = "XNAS-20250602-5KM3HL5BUW";

        let mock_server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(basic_auth(API_KEY, ""))
            .and(path(format!("/v{API_VERSION}/batch.get_job_details")))
            .and(query_param("job_id", JOB_ID))
            .respond_with(
                ResponseTemplate::new(StatusCode::OK.as_u16()).set_body_json(json!({
                    "id": JOB_ID,
                    "user_id": "test_user",
                    "cost_usd": 10.50,
                    "dataset": "XNAS.ITCH",
                    "symbols": "TSLA",
                    "stype_in": "raw_symbol",
                    "stype_out": "instrument_id",
                    "schema": SCHEMA.as_str(),
                    "start": "2023-06-14T00:00:00.000000000Z",
                    "end": "2023-06-17T00:00:00.000000000Z",
                    "limit": null,
                    "encoding": "dbn",
                    "compression": "zstd",
                    "pretty_px": false,
                    "pretty_ts": false,
                    "map_symbols": false,
                    "split_symbols": false,
                    "split_duration": "day",
                    "split_size": null,
                    "delivery": "download",
                    "state": "done",
                    "ts_received": "2023-07-19T23:00:04.095538123Z",
                    "ts_queued": "2023-07-19T23:00:08.095538123Z",
                    "ts_process_start": "2023-07-19T23:01:04.000000000Z",
                    "ts_process_done": "2023-07-19T23:02:04.000000000Z",
                    "ts_expiration": "2023-08-19T23:00:00.000000000Z",
                    "progress": 100
                })),
            )
            .mount(&mock_server)
            .await;
        let mut target = client(&mock_server);
        let job_desc = target.batch().get_job_details(JOB_ID).await?;
        assert_eq!(job_desc.id, JOB_ID);
        assert_eq!(job_desc.dataset, "XNAS.ITCH");
        assert_eq!(job_desc.state, JobState::Done);
        assert_eq!(job_desc.progress, Some(100));
        Ok(())
    }

    #[tokio::test]
    async fn test_download_keeps_url_query() -> crate::Result<()> {
        const JOB_ID: &str = "XNAS-20240711-Q5D8WRF377";
        const FILENAME: &str = "metadata.json";
        const DATA: &[u8] = br#"{"version":1}"#;

        let mock_server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(basic_auth(API_KEY, ""))
            .and(path(format!("/v{API_VERSION}/batch.list_files")))
            .and(query_param("job_id", JOB_ID))
            .respond_with(
                ResponseTemplate::new(StatusCode::OK.as_u16()).set_body_json(json!([{
                    "filename": FILENAME,
                    "size": DATA.len(),
                    "hash": format!("sha256:{}", Sha256::digest(DATA).encode_hex::<String>()),
                    "urls": {
                        "https": format!(
                            "https://hist.databento.com/v{API_VERSION}/batch.download?job_id={JOB_ID}&filename={FILENAME}"
                        ),
                    },
                }])),
            )
            .mount(&mock_server)
            .await;
        // Only matches when the query from the URL is sent
        Mock::given(method("GET"))
            .and(basic_auth(API_KEY, ""))
            .and(path(format!("/v{API_VERSION}/batch.download")))
            .and(query_param("job_id", JOB_ID))
            .and(query_param("filename", FILENAME))
            .respond_with(ResponseTemplate::new(StatusCode::OK.as_u16()).set_body_bytes(DATA))
            .expect(1)
            .mount(&mock_server)
            .await;
        let temp_dir = tempfile::TempDir::new().unwrap();
        let mut target = client(&mock_server);
        let paths = target
            .batch()
            .download(
                &DownloadParams::builder()
                    .output_dir(temp_dir.path())
                    .job_id(JOB_ID)
                    .filename_to_download(FILENAME)
                    .build(),
            )
            .await?;
        assert_eq!(paths, vec![temp_dir.path().join(JOB_ID).join(FILENAME)]);
        assert_eq!(tokio::fs::read(&paths[0]).await?, DATA);

        Ok(())
    }

    const DOWNLOAD_JOB_ID: &str = "GLBX-20220610-5DEFXVTMSM";
    const DOWNLOAD_FILENAME: &str = "glbx-mdp3-20220610.mbo.csv.zst";
    const DOWNLOAD_DATA: &[u8] = b"unittest";

    async fn mock_list_files(mock_server: &MockServer) {
        Mock::given(method("GET"))
            .and(path(format!("/v{API_VERSION}/batch.list_files")))
            .and(query_param("job_id", DOWNLOAD_JOB_ID))
            .respond_with(
                ResponseTemplate::new(StatusCode::OK.as_u16()).set_body_json(json!([{
                    "filename": DOWNLOAD_FILENAME,
                    "size": DOWNLOAD_DATA.len(),
                    "hash": format!(
                        "sha256:{}",
                        Sha256::digest(DOWNLOAD_DATA).encode_hex::<String>()
                    ),
                    "urls": {
                        "https": format!(
                            "{}/v{API_VERSION}/batch.download/{DOWNLOAD_FILENAME}",
                            mock_server.uri()
                        ),
                    },
                }])),
            )
            .mount(mock_server)
            .await;
    }

    async fn download(mock_server: &MockServer, output_dir: &Path) -> crate::Result<()> {
        client(mock_server)
            .batch()
            .download(
                &DownloadParams::builder()
                    .output_dir(output_dir)
                    .job_id(DOWNLOAD_JOB_ID)
                    .filename_to_download(DOWNLOAD_FILENAME)
                    .build(),
            )
            .await?;
        Ok(())
    }

    #[derive(Clone, Default)]
    struct LogCapture(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    impl std::io::Write for LogCapture {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogCapture {
        type Writer = Self;

        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    impl LogCapture {
        fn contents(&self) -> String {
            String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
        }
    }

    #[rstest]
    #[case::range_honored(StatusCode::PARTIAL_CONTENT, &DOWNLOAD_DATA[4..])]
    #[case::range_ignored(StatusCode::OK, DOWNLOAD_DATA)]
    #[tokio::test]
    async fn test_download_resume(
        #[case] status: StatusCode,
        #[case] body: &'static [u8],
    ) -> crate::Result<()> {
        let mock_server = MockServer::start().await;
        mock_list_files(&mock_server).await;
        Mock::given(method("GET"))
            .and(path(format!(
                "/v{API_VERSION}/batch.download/{DOWNLOAD_FILENAME}"
            )))
            .and(header("Range", "bytes=4-"))
            .respond_with(ResponseTemplate::new(status.as_u16()).set_body_bytes(body))
            .expect(1)
            .mount(&mock_server)
            .await;
        let temp_dir = tempfile::TempDir::new().unwrap();
        let file_path = temp_dir
            .path()
            .join(DOWNLOAD_JOB_ID)
            .join(DOWNLOAD_FILENAME);
        tokio::fs::create_dir_all(file_path.parent().unwrap()).await?;
        tokio::fs::write(&file_path, &DOWNLOAD_DATA[..4]).await?;
        let logs = LogCapture::default();
        let _guard = tracing::subscriber::set_default(
            tracing_subscriber::fmt()
                .with_writer(logs.clone())
                .with_ansi(false)
                .finish(),
        );

        download(&mock_server, temp_dir.path()).await?;

        assert_eq!(tokio::fs::read(&file_path).await?, DOWNLOAD_DATA);
        assert!(!logs.contents().contains("failed checksum verification"));
        Ok(())
    }

    #[tokio::test]
    async fn test_download_existing_file_failed_checksum_warns() -> crate::Result<()> {
        const CORRUPT_DATA: &[u8] = b"unitTEST";
        let mock_server = MockServer::start().await;
        mock_list_files(&mock_server).await;
        Mock::given(method("GET"))
            .and(path(format!(
                "/v{API_VERSION}/batch.download/{DOWNLOAD_FILENAME}"
            )))
            .respond_with(ResponseTemplate::new(StatusCode::OK.as_u16()))
            .expect(0)
            .mount(&mock_server)
            .await;
        let temp_dir = tempfile::TempDir::new().unwrap();
        let file_path = temp_dir
            .path()
            .join(DOWNLOAD_JOB_ID)
            .join(DOWNLOAD_FILENAME);
        tokio::fs::create_dir_all(file_path.parent().unwrap()).await?;
        tokio::fs::write(&file_path, CORRUPT_DATA).await?;

        for _ in 0..2 {
            let logs = LogCapture::default();
            let _guard = tracing::subscriber::set_default(
                tracing_subscriber::fmt()
                    .with_writer(logs.clone())
                    .with_ansi(false)
                    .finish(),
            );
            download(&mock_server, temp_dir.path()).await?;
            assert!(logs.contents().contains("failed checksum verification"));
        }
        assert_eq!(tokio::fs::read(&file_path).await?, CORRUPT_DATA);
        Ok(())
    }

    #[test]
    fn test_deserialize_compression() {
        #[derive(serde::Deserialize)]
        struct Test {
            #[serde(deserialize_with = "deserialize_compression")]
            compression: Compression,
        }

        const JSON: &str =
            r#"[{"compression":null}, {"compression":"none"}, {"compression":"zstd"}]"#;
        let res: Vec<Test> = serde_json::from_str(JSON).unwrap();
        assert_eq!(
            res.into_iter().map(|t| t.compression).collect::<Vec<_>>(),
            vec![Compression::None, Compression::None, Compression::Zstd]
        );
    }
}
