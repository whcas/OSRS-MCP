//! Decoding of call arguments, with client-safe guidance on failure.
//!
//! - `decode` drives Serde once and keeps the facts of a rejection.
//! - `published` looks up what the configured input schema discloses.
//! - `diagnostics` combines the two into a bounded message.

mod decode;
mod diagnostics;
mod published;

use rmcp::model::JsonObject;
use serde::de::DeserializeOwned;

use crate::PublishedInput;

/// Limits on the published names and choice lists that guidance may quote.
const MAX_NAME_BYTES: usize = 128;
const MAX_CHOICES: usize = 20;

impl PublishedInput {
    /// Decodes one argument object, or explains why it was rejected without
    /// repeating anything the caller supplied.
    pub(super) fn decode<T: DeserializeOwned>(&self, arguments: JsonObject) -> Result<T, String> {
        decode::decode(arguments).map_err(|rejection| diagnostics::describe(&rejection, &self.0))
    }
}
