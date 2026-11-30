//! Language adapters. V1 has one: Python. The adapter boundary is the
//! canonical snapshot graph in `crate::model`; no other language is
//! implemented until Python V1 is validated (SDD §19).

pub mod python;
