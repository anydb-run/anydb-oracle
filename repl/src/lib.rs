//! Oracle SCN logical replication.
//!
//! Inbound streams decode upstream commits into the shared
//! [`anydb_engine_spi::ReplSourceSpi`] contract and track an Oracle system
//! change number, while outbound streams encode ordered [`anydb_cdc`] batches
//! as TNS packets through [`anydb_engine_spi::ReplSinkSpi`]. Durable checkpoints
//! live in the shared replication tables and replay rows stay in the engine
//! keyspace.

#![cfg_attr(docsrs, feature(doc_cfg))]
#![forbid(unsafe_code)]

mod batch;
mod decode;
mod error;
mod sink;
mod source;

pub use batch::{OracleBatchParts, OracleChange, OracleChangeBatch, OracleChangeKind};
pub use decode::decode_batch;
pub use error::{Error, Result};
pub use sink::{BATCH_MAGIC, OracleReplSink, TnsFrame};
pub use source::{
  INBOUND_SLOT_ID, NoDdlHook, OracleReplSource, OracleScn, checkpoint_key, peer_of, pipeline_cfg,
  replay_prefix, source_tag,
};
