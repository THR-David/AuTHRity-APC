//! AuTHRity APC Engine Library
//! 
//! Core DMC controller library providing:
//! - DMC algorithm implementation
//! - Model loading and configuration
//! - OPC UA communication utilities

pub mod calcs;
pub mod config;
pub mod dmc;
pub mod identify;
pub mod interlocks;
pub mod modelloader;
pub mod opc_interface;
pub mod steady_state;
