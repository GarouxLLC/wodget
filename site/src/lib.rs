//! The Wodget website.
//!
//! [`site::build`] assembles the site from the developer guide, the example
//! sources it links, the compiled site app and the browser compiler.
//! [`playground`] supplies the site app's provider package and operator
//! approval. Both read repository files only; running the compiler and
//! writing output are left to the command-line driver in `main.rs`.

pub mod components;
pub mod diagram;
pub mod errors;
pub mod flow;
pub mod highlight;
pub mod markdown;
pub mod playground;
pub mod repo;
pub mod site;
