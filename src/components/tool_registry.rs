//! The tool registry component: the registered [`ToolRegistry`] capability.
//!
//! Boot builds the catalogue once from the host's tool families and registers it behind the
//! contract; components and commands resolve the registry rather than a concrete catalogue.

use crate::contracts::tool::{ToolCatalog, ToolRegistry};

/// The catalogue snapshot registered at boot.
pub struct CatalogueRegistry {
    catalog: ToolCatalog,
}

impl CatalogueRegistry {
    pub fn new(catalog: ToolCatalog) -> Self {
        Self { catalog }
    }
}

impl ToolRegistry for CatalogueRegistry {
    fn catalogue(&self) -> ToolCatalog {
        self.catalog.clone()
    }
}
