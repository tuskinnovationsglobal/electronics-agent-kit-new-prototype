//! # eak-library — component library management (library data, not EAK-IR)
//!
//! * `part`    – MPN-keyed part records: identity is (manufacturer, MPN) after normalisation;
//!   a merged part keeps every source's record and names disagreements instead of picking one.
//!   Each record carries datasheet references (URL and/or hashed local copy, revision, retrieval
//!   time) and typed specifications whose origin is a source, a person, or an AI needing review.
//! * `source`  – the provider-independent [`source::PartSource`] trait and the resolver that
//!   merges exact hits by key, keeps fuzzy hits as suggestions, and never calls a source that
//!   is not ready.
//! * `sources` – adapters: the built-in starter library, and any supplier integration that
//!   already yields `SourcingRecord`s (no network code and no supplier call in this crate).
//! * land patterns – [`LandPatternSpec`] / [`PadSpec`], the datasheet land-pattern table a
//!   footprint is verified against. The type lives in `eak_validation::footprint` (this crate
//!   depends on eak-validation, not the other way round, ADR-0052) and is re-exported here.
//! * `selection` – role-driven candidate search against typed criteria, candidate comparison,
//!   and alternative / equivalence checks; an unstated or unreviewed value is unknown, never a
//!   pass (M5.1, M5.6, M5.7).
//! * `mpn`     – MPN discovery (exact, prefix and partial MPN matches across ready sources) and
//!   manufacturer identification from a sourced alias table, with an explicit unknown result.
//! * `kicad`   – KiCad `.kicad_sym` / `.kicad_mod` export, the inverse of the clean-room reader
//!   in `eak_core::kicad_import`, with every loss reported.
//! * `db`     – local SQLite library database: items with a token index for prefix search, and
//!   a cache of source answers that keeps each retrieval time.
//! * `kicad_lib` – KiCad library folder import (sym-lib-table / fp-lib-table, symbol-footprint
//!   pairing, 3D model references found only when on disk).
//!
//! Nothing here mutates a design: a part enters a project only through `Engine::execute`
//! (`UpsertComponentDefinition`) in the layers above. Nothing here is verified by import or by
//! being stored.

pub mod db;
pub mod kicad;
pub mod kicad_lib;
pub mod kicad_project;
pub mod mpn;
pub mod part;
pub mod selection;
pub mod source;
pub mod sources;

pub use eak_validation::footprint::{LandPatternSpec, PadSpec};
pub use mpn::{discover, identify_manufacturer, Discovery, ManufacturerId, MpnMatch};
pub use part::{Part, PartKey, PartKeyError, PartRecord, SourceId, Spec, SpecOrigin, SpecValue};
pub use selection::{
    check_equivalence, compare, search_candidates, CandidateSearch, Comparison, Criterion,
    CriterionKind, Equivalence, EquivalenceVerdict, FamilyRequirement, Outcome, Rule, Subject,
    Verdict,
};
pub use source::{resolve, PartQuery, PartSource, Resolution, SourceStatus};
pub use sources::{lcsc::LcscSlot, live::LiveDistributorAdapter, local::LocalListSource};
