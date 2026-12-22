# databento-rs

[![build](https://github.com/databento/databento-rs/actions/workflows/build.yaml/badge.svg)](https://github.com/databento/databento-rs/actions/workflows/build.yaml)
[![Documentation](https://img.shields.io/docsrs/databento)](https://docs.rs/databento/latest/databento/)
[![license](https://img.shields.io/github/license/databento/databento-rs?color=blue)](./LICENSE)
[![Current Crates.io Version](https://img.shields.io/crates/v/databento.svg)](https://crates.io/crates/databento)
[![Slack](https://img.shields.io/badge/join_Slack-community-darkblue.svg?logo=slack)](https://to.dbn.to/slack)

The official Rust client library for [Databento](https://databento.com).
Key features include:

- Licensed distributor of market data from [70+ markets](https://databento.com/venues).
- Fast, lightweight access to both live and historical data.
- [Multiple schemas](https://databento.com/docs/schemas) such as MBO, MBP, top of book, OHLCV, last sale, and more.
- [Fully normalized](https://databento.com/docs/conventions/normalization?lang=rust), i.e. identical message schemas for live and historical data, across multiple asset classes.
- Mappings between different symbology systems, including [smart symbology](https://databento.com/docs/conventions/symbology?lang=rust) for futures rollovers.
- [Point-in-time](https://databento.com/docs/schemas/instrument-definitions) instrument definitions, free of look-ahead bias and retroactive adjustments.
- Reads and stores market data in an extremely efficient file format using [Databento Binary Encoding](https://databento.com/docs/conventions/databento-binary-encoding).
- [PTP timestamps](https://databento.com/docs/conventions/common-fields-enums-types#timestamps) with sub-microsecond synchronization across venues.
- Support for [batch download](https://databento.com/docs/api-historical/batch?lang=rust) of flat files.
- [Reference data](https://databento.com/docs/api-reference-data?lang=rust) including corporate actions, adjustment factors, and security master.
- CSV and JSON conversion with the re-exported [`dbn` encoders](https://docs.rs/dbn/latest/dbn/encode/index.html).

The library is built on top of the tokio asynchronous runtime.

You can find getting started tutorials, full API method documentation, examples with output on the
[Databento docs site](https://databento.com/docs/?lang=rust).

## Resources

Quick links to guides and examples on the [Databento docs site](https://databento.com/docs/?lang=rust):

| Data formats | Frequency | Futures | Options | Equities | API features |
| --- | --- | --- | --- | --- | --- |
| [L3: Full order book](https://databento.com/docs/schemas/mbo) | [Tick-by-tick](https://databento.com/docs/schemas/trades) | [Continuous contracts](https://databento.com/docs/examples/symbology/continuous) | [Stock options](https://databento.com/docs/examples/options/equity-options-introduction#opra) | [Stocks](https://databento.com/docs/examples/equities/equities-introduction#finding-an-equities-dataset) | [Flat files](https://databento.com/docs/portal/batch-download) |
| [L2: Market depth](https://databento.com/docs/schemas/mbp-10) | [Second](https://databento.com/docs/schemas/ohlcv) | [Front month](https://databento.com/docs/examples/symbology/continuous) | [ETF options](https://databento.com/docs/examples/options/equity-options-introduction#opra) | [ETFs](https://databento.com/docs/examples/equities/equities-introduction#finding-an-equities-dataset) | [DBN](https://databento.com/docs/examples/basics-historical/encodings) |
| [L1: Top of book](https://databento.com/docs/schemas/mbp-1) | [Minute](https://databento.com/docs/schemas/ohlcv) | [Back months](https://databento.com/docs/examples/symbology/parent-symbology) | [Index options](https://databento.com/docs/examples/options/zero-dte-options) | [NBBO](https://databento.com/docs/examples/equities/consolidated-bbo) | [CSV](https://databento.com/docs/examples/basics-historical/encodings) |
| [Trades](https://databento.com/docs/schemas/trades) | [Hourly](https://databento.com/docs/schemas/ohlcv) | [Open interest](https://databento.com/docs/examples/futures/retrieving-oi-and-settlement-prices) | [Option chains](https://databento.com/docs/examples/options/equity-options-introduction#using-parent-symbology-to-fetch-an-option-chain) | [Closing prices](https://databento.com/docs/examples/equities/closing-prices) | [JSON](https://databento.com/docs/examples/basics-historical/encodings) |
| [Quotes](https://databento.com/docs/schemas/bbo) | [Daily](https://databento.com/docs/schemas/ohlcv) | [Settlement prices](https://databento.com/docs/examples/futures/retrieving-oi-and-settlement-prices) | [Expirations](https://databento.com/docs/examples/options/equity-options-introduction#using-instrument-definitions-to-get-symbols-strike-prices-and-expirations) | [Auction imbalance](https://databento.com/docs/examples/equities/auction-imbalance) | [Parquet](https://databento.com/docs/examples/basics-historical/encodings) |
| [BBO](https://databento.com/docs/schemas/bbo) | [End of day](https://databento.com/docs/schemas/ohlcv) | [Cleared volume](https://databento.com/docs/examples/futures/retrieving-oi-and-settlement-prices) | [Strikes](https://databento.com/docs/examples/options/equity-options-introduction#using-instrument-definitions-to-get-symbols-strike-prices-and-expirations) | [Pre-market](https://databento.com/docs/examples/equities/equities-premarket-movers) | [Write to disk](https://databento.com/docs/examples/basics-historical/encodings) |
| [OHLCV](https://databento.com/docs/schemas/ohlcv) |  | [Expirations](https://databento.com/docs/examples/futures/futures-introduction) | [0DTE](https://databento.com/docs/examples/options/zero-dte-options) | [Dividends](https://databento.com/docs/examples/corporate-actions/dividends) | [Read from disk](https://databento.com/docs/examples/basics-historical/encodings) |
| [Statistics](https://databento.com/docs/schemas/statistics) |  | [Tick size](https://databento.com/blog/tick-sizes-and-values) | [Underlying prices](https://databento.com/docs/examples/options/options-and-futures) | [Splits](https://databento.com/docs/examples/corporate-actions/splits-and-reverse-splits) | [Snapshots](https://databento.com/docs/conventions/mbo-snapshot) |
| [Market status](https://databento.com/docs/schemas/status) |  | [Spreads](https://databento.com/docs/examples/symbology/parent-symbology) | [Open interest](https://databento.com/docs/examples/options/equity-open-interest) | [LULD](https://databento.com/docs/datasets/equs-sip#limit-up-limit-down-luld-price-bands) | [Market replay](https://databento.com/docs/api-live/basics/intraday-replay) |
| [Trading halts](https://databento.com/docs/examples/basics-historical/halts) |  | [User defined instruments](https://databento.com/docs/examples/symbology/parent-symbology) | [Volume](https://databento.com/docs/examples/options/equity-open-interest) | [Circuit breakers](https://databento.com/docs/datasets/equs-sip#market-wide-circuit-breaker-mwcb-levels) | [Timestamping](https://databento.com/docs/architecture/timestamping-guide) |
| [Trading hours](https://databento.com/docs/examples/futures/trading-hours) |  | [Options on futures](https://databento.com/docs/examples/options/options-with-underlying) | [Implied volatility](https://databento.com/docs/examples/options/estimating-implied-volatility) |  | [Performance optimization](https://databento.com/docs/architecture/performance-optimization) |
| [Instrument definitions](https://databento.com/docs/schemas/instrument-definitions) |  |  | [Greeks](https://databento.com/blog/option-greeks) | **Indices** | [Latency](https://databento.com/docs/architecture/architecture-diagram) |
|  |  |  |  | [Spot indices](https://databento.com/docs/examples/indices/indices-introduction) | [Cloud interconnects](https://databento.com/docs/architecture/dedicated-connectivity-guide) |
|  |  |  |  | [Implied indices](https://databento.com/docs/examples/indices/implied-spx-index) | [Cross-connects](https://databento.com/docs/architecture/dedicated-connectivity-guide) |
|  |  |  |  | [Moneyness](https://databento.com/docs/examples/indices/option-moneyness) | [Raw PCAP files](https://databento.com/blog/download-and-merge-pcaps-with-databento-for-market-replay) |
|  |  |  |  | [VIX and SPX](https://databento.com/docs/examples/indices/spx-and-the-vix) |  |

## Using with AI agents

Point your coding agent or LLM at [`llms.txt`](https://databento.com/docs/llms.txt), a machine-readable index of the Databento docs.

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

## Contributing

We welcome feedback through GitHub issues and discussions, as well as our [community Slack](https://to.dbn.to/slack).
This repository is a mirror of our internal codebase, so we don't merge pull requests directly,
but we can commit changes upstream with the original author credited.
See [CONTRIBUTING.md](./CONTRIBUTING.md) for details.

## License

Distributed under the [Apache 2.0 License](https://www.apache.org/licenses/LICENSE-2.0.html).
