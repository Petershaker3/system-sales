//! Inventory services (SP-2).
//!
//! Introduced by the slice `ADR-012` §7 was waiting for, where
//! `departments.cost_method` stops being inert configuration.

pub mod imei;
pub mod stock;