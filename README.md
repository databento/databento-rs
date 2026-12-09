# databento-rs

[![build](https://github.com/databento/databento-rs/actions/workflows/build.yaml/badge.svg)](https://github.com/databento/databento-rs/actions/workflows/build.yaml)
[![Documentation](https://img.shields.io/docsrs/databento)](https://docs.rs/databento/latest/databento/)
[![license](https://img.shields.io/github/license/databento/databento-rs?color=blue)](./LICENSE)
[![Current Crates.io Version](https://img.shields.io/crates/v/databento.svg)](https://crates.io/crates/databento)
[![Slack](https://img.shields.io/badge/join_Slack-community-darkblue.svg?logo=slack)](https://to.dbn.to/slack)

The official Rust client library for [Databento](https://databento.com).
Key features include:

- Fast, lightweight access to live and historical data from [many venues](https://databento.com/venues)
- [Multiple schemas](https://databento.com/docs/schemas) such as MBO, MBP, top of book, OHLCV, last sale, and more
- [Fully normalized](https://databento.com/docs/conventions/normalization?lang=rust) message schemas, identical for live and historical data across asset classes
- Mappings between symbology systems, including [smart symbology](https://databento.com/docs/conventions/symbology?lang=rust) for futures rollovers
- [Point-in-time](https://databento.com/docs/schemas/instrument-definitions) instrument definitions, free of look-ahead bias and retroactive adjustments
- [PTP timestamps](https://databento.com/docs/conventions/common-fields-enums-types#timestamps) synchronized across venues with sub-microsecond accuracy
- Efficient storage and streaming with [Databento Binary Encoding (DBN)](https://databento.com/docs/conventions/databento-binary-encoding)
- [Batch download](https://databento.com/docs/api-historical/batch?lang=rust) of flat files
- [Reference data](https://databento.com/docs/api-reference-data?lang=rust) including corporate actions, adjustment factors, and security master
- CSV and JSON conversion with the re-exported [`dbn` encoders](https://docs.rs/dbn/latest/dbn/encode/index.html)

The library is built on top of the tokio asynchronous runtime.

You can find getting started tutorials, full API method documentation, examples with output on the
[Databento docs site](https://databento.com/docs/?lang=rust).

## Installation

To add the crate to an existing project, run the following command:
```sh
cargo add databento
```

### Feature flags

- `historical`: enables the historical client for data older than 24 hours and the reference client
- `live`: enables the live client for real-time and intraday historical data
- `chrono`: enables passing `chrono` types as datetime parameters

By default, both the `live` and `historical` features are enabled and the historical client uses `rustls` for TLS.
To use a different TLS implementation, disable default features for both the databento crate and [reqwest](https://github.com/seanmonstar/reqwest).
```toml
databento = { features = ["historical"], default-features = false }
reqwest = { features = ["native-tls"], default-features = false }
```

## Usage

### Historical

Here is a simple program that fetches 10 minutes worth of historical trades for E-mini S&P 500 futures from CME Globex:
```rust no_run
use std::error::Error;

use databento::{
    dbn::{decode::DbnMetadata, Dataset, SType, Schema, TradeMsg},
    historical::timeseries::GetRangeParams,
    HistoricalClient,
};
use time::macros::{date, datetime};

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let mut client = HistoricalClient::builder().key_from_env()?.build()?;
    let mut decoder = client
        .timeseries()
        .get_range(
            &GetRangeParams::builder()
                .dataset(Dataset::GlbxMdp3)
                .date_time_range(datetime!(2022-06-10 14:30 UTC)..datetime!(2022-06-10 14:40 UTC))
                .symbols("ES.FUT")
                .stype_in(SType::Parent)
                .schema(Schema::Trades)
                .build(),
        )
        .await?;
    let symbol_map = decoder
        .metadata()
        .symbol_map_for_date(date!(2022 - 06 - 10))?;
    while let Some(trade) = decoder.decode_record::<TradeMsg>().await? {
        let symbol = &symbol_map[trade];
        println!("Received trade for {symbol}: {trade:?}");
    }
    Ok(())
}
```

To run this program, set the `DATABENTO_API_KEY` environment variable with an API key and run `cargo run --example historical`.

### Live

Real-time and intraday replay is provided through the Live clients.
Here is a simple program that fetches the next E-mini S&P 500 futures trade:

```rust no_run
use std::error::Error;

use databento::{
    dbn::{Dataset, PitSymbolMap, SType, Schema, TradeMsg},
    live::Subscription,
    LiveClient,
};

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let mut client = LiveClient::builder()
        .key_from_env()?
        .dataset(Dataset::GlbxMdp3)
        .build()
        .await?;
    client
        .subscribe(
            Subscription::builder()
                .symbols("ES.FUT")
                .schema(Schema::Trades)
                .stype_in(SType::Parent)
                .build(),
        )
        .await
        .unwrap();
    client.start().await?;

    let mut symbol_map = PitSymbolMap::new();
    // Get the next trade
    while let Some(rec) = client.next_record().await? {
        if let Some(trade) = rec.get::<TradeMsg>() {
            let symbol = &symbol_map[trade];
            println!("Received trade for {symbol}: {trade:?}");
            break;
        }
        symbol_map.on_record(rec)?;
    }
    Ok(())
}
```

To run this program, set the `DATABENTO_API_KEY` environment variable with an API key and run `cargo run --example live`

### Reference

Corporate actions, adjustment factors, and security master data are provided through the Reference client.
Here is a simple program that fetches the dividends Apple paid in 2024:

```rust no_run
use std::error::Error;

use databento::{
    reference::{corporate::GetRangeParams, Country, Event},
    ReferenceClient,
};
use time::macros::date;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let mut client = ReferenceClient::builder().key_from_env()?.build()?;
    let actions = client
        .corporate_actions()
        .get_range(
            &GetRangeParams::builder()
                .symbols("AAPL")
                .start(date!(2024 - 01 - 01))
                .end(date!(2025 - 01 - 01))
                .events([Event::Div])
                .countries([Country::Us])
                .build(),
        )
        .await?;
    for action in actions {
        println!("{action:?}");
    }
    Ok(())
}
```

To run this program, set the `DATABENTO_API_KEY` environment variable with an API key and run `cargo run --example reference`.

## License

Distributed under the [Apache 2.0 License](https://www.apache.org/licenses/LICENSE-2.0.html).
