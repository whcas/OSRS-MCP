//! What a source holds, for status reports: counts and the revision dates
//! of its pages.

use rusqlite::OptionalExtension;

use super::{Operation, SourceId, Store, StoreError, find_source, stored_revision_time};
use crate::wiki::RevisionTimestamp;

/// Counts and revision dates for one source. Revision dates are when the
/// imported revisions were saved on the Wiki, not when they were imported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceStats {
    /// Pages that are not redirects.
    pub pages: u64,
    /// Redirect pages.
    pub redirects: u64,
    /// Chunks (the units search returns).
    pub chunks: u64,
    /// Chunks that are only template calls, whose substance is not searchable text.
    pub template_only_chunks: u64,
    /// The earliest saved revision among the pages, if any page exists.
    pub oldest_revision: Option<RevisionTimestamp>,
    /// The latest saved revision among the pages, if any page exists.
    pub newest_revision: Option<RevisionTimestamp>,
}

impl Store {
    /// Counts and revision dates for `source`. An unknown source has none.
    ///
    /// # Errors
    ///
    /// Fails on a database error or if a stored value is invalid.
    pub fn stats(&self, source: &SourceId) -> Result<SourceStats, StoreError> {
        let Some(key) = find_source(&self.connection, source)? else {
            return Ok(SourceStats {
                pages: 0,
                redirects: 0,
                chunks: 0,
                template_only_chunks: 0,
                oldest_revision: None,
                newest_revision: None,
            });
        };
        let (pages, redirects) = self.page_counts(key)?;
        let (chunks, template_only_chunks) = self.chunk_counts(key)?;
        Ok(SourceStats {
            pages,
            redirects,
            chunks,
            template_only_chunks,
            oldest_revision: self.edge_revision(key, "ASC")?,
            newest_revision: self.edge_revision(key, "DESC")?,
        })
    }

    fn page_counts(&self, key: i64) -> Result<(u64, u64), StoreError> {
        self.count_pair(
            "SELECT COUNT(*) FILTER (WHERE redirect_target IS NULL),
                    COUNT(*) FILTER (WHERE redirect_target IS NOT NULL)
             FROM page WHERE source_id = ?1",
            key,
        )
    }

    fn chunk_counts(&self, key: i64) -> Result<(u64, u64), StoreError> {
        self.count_pair(
            "SELECT COUNT(*), COUNT(*) FILTER (WHERE kind = 'template_only')
             FROM chunk WHERE source_id = ?1",
            key,
        )
    }

    fn count_pair(&self, sql: &str, key: i64) -> Result<(u64, u64), StoreError> {
        let (first, second): (i64, i64) = self
            .connection
            .query_row(sql, [key], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(StoreError::database(Operation::Read))?;
        Ok((count(first)?, count(second)?))
    }

    /// The revision time of the page with the earliest (`ASC`) or latest
    /// (`DESC`) saved revision; ties go to the lower page id.
    fn edge_revision(
        &self,
        key: i64,
        direction: &str,
    ) -> Result<Option<RevisionTimestamp>, StoreError> {
        let sql = format!(
            "SELECT revision_time FROM page WHERE source_id = ?1
             ORDER BY revision_seconds {direction}, page_id LIMIT 1"
        );
        let text: Option<String> = self
            .connection
            .query_row(&sql, [key], |row| row.get(0))
            .optional()
            .map_err(StoreError::database(Operation::Read))?;
        text.as_deref().map(stored_revision_time).transpose()
    }
}

fn count(value: i64) -> Result<u64, StoreError> {
    u64::try_from(value).map_err(|_| StoreError::Corrupt { what: "count" })
}

#[cfg(test)]
mod tests {
    use super::super::tests::{Fixture, import, page};

    fn redirect(id: u64, revision: u64, target: &str) -> crate::wiki::ImportedPage {
        let mut result = page(id, revision, "#REDIRECT");
        result.redirect_target = crate::wiki::PageTitle::new(target.to_owned());
        result
    }

    #[test]
    fn an_unknown_source_has_nothing() {
        let fixture = Fixture::new();
        let stats = fixture.open().stats(&fixture.source).unwrap();
        assert_eq!(stats.pages, 0);
        assert_eq!(stats.oldest_revision, None);
    }

    #[test]
    fn pages_redirects_and_chunks_are_counted_apart() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        import(
            &mut store,
            &fixture.source,
            &[
                page(1, 10, "== A ==\nProse text."),
                page(2, 20, "== B ==\n{{Only a template}}"),
                redirect(3, 30, "Page 1"),
            ],
        );
        let stats = store.stats(&fixture.source).unwrap();
        assert_eq!((stats.pages, stats.redirects), (2, 1));
        assert_eq!(stats.template_only_chunks, 1);
        assert!(stats.chunks >= 2);
        assert_eq!(stats.oldest_revision, stats.newest_revision);
        assert!(stats.oldest_revision.is_some());
    }
}
