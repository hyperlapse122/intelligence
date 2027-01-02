#[cfg(any(feature = "sqlite", feature = "postgres"))]
pub use sea_orm_migration::seaql_migrations;
#[cfg(feature = "access")]
pub mod access;
#[cfg(feature = "d1")]
pub mod cloud;
#[cfg(feature = "sqlite")]
pub mod files;
#[cfg(feature = "access")]
pub mod inbox;
#[cfg(feature = "sqlite")]
pub mod learning;
#[cfg(feature = "sqlite")]
pub mod monitor;
#[cfg(feature = "sqlite")]
pub mod operator;
#[cfg(feature = "access")]
pub mod run;
#[cfg(feature = "postgres")]
pub mod service;
#[cfg(feature = "sqlite")]
pub mod voice;
#[cfg(any(feature = "sqlite", feature = "postgres"))]
pub mod work;
