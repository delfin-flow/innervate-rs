//! The application registry (JigsawFlow §1): one flat, typed service locator.

use singleton_registry::define_registry;

define_registry!(app);
