//! Run the same mail and storage tests on Unix hosts without a Mac desktop.
//! The app includes them directly when testing the desktop.
#![cfg(not(feature = "desktop"))]

#[path = "../src/domain/mod.rs"]
pub mod domain;
#[path = "../src/store/mod.rs"]
pub mod store;
