//! Importing artwork and models.

/// Layer import's working state, which belongs to no session.
#[derive(Debug, Default)]
pub struct Importer {}

impl crate::workbench::Workbench {
    #[must_use]
    pub const fn importer(&self) -> &Importer {
        &self.importer
    }
}
