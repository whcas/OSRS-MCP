//! A market source for the server's tests, in which every lookup succeeds and
//! finds nothing. The market tools are tested in the `market-tools` crate.

use std::collections::BTreeMap;
use std::future::ready;

use market_data::{Endpoint, ItemInfo, LatestPrices, Observed, Provenance, WorldType};
use market_tools::{MarketData, MarketFuture};
use osrs_types::{ItemId, UnixSeconds};

#[derive(Debug)]
pub(super) struct EmptyMarket;

fn observed<T>(endpoint: Endpoint, value: T) -> Observed<T> {
    Observed {
        value,
        provenance: Provenance {
            world_type: WorldType::Hardcore,
            endpoint,
            source_url: format!("https://example.invalid/{}", endpoint.path()),
            retrieved_at: UnixSeconds(0),
        },
    }
}

impl MarketData for EmptyMarket {
    fn mapping(&self) -> MarketFuture<'_, Vec<ItemInfo>> {
        Box::pin(ready(Ok(observed(Endpoint::Mapping, Vec::new()))))
    }

    fn latest(&self, _: ItemId) -> MarketFuture<'_, BTreeMap<ItemId, LatestPrices>> {
        Box::pin(ready(Ok(observed(Endpoint::Latest, BTreeMap::new()))))
    }
}
