use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};

macro_rules! counter {
    ($name:ident) => { static $name: AtomicU64 = AtomicU64::new(0); };
}
counter!(DB_OPEN_RW);
counter!(DB_OPEN_RO);
counter!(CONTENT_HASH_HIT);
counter!(CONTENT_HASH_MISS);
counter!(CONTENT_HASH_BYTES);
counter!(CATALOG_DIRECTORY_SCANS);
counter!(CATALOG_SCOPE_SCANS);
counter!(CATALOG_ENTRIES);
counter!(X_ACCEL_RESPONSES);
counter!(SHARE_STREAM_RESPONSES);
counter!(UPLOAD_DATA_SYNCS);
counter!(CORE_EVENTS);

fn inc(counter:&AtomicU64,value:u64){counter.fetch_add(value,Ordering::Relaxed);}
pub fn db_open_rw(){inc(&DB_OPEN_RW,1)}
pub fn db_open_ro(){inc(&DB_OPEN_RO,1)}
pub fn hash_hit(){inc(&CONTENT_HASH_HIT,1)}
pub fn hash_miss(bytes:u64){inc(&CONTENT_HASH_MISS,1);inc(&CONTENT_HASH_BYTES,bytes)}
pub fn catalog_directory_scan(entries:usize){inc(&CATALOG_DIRECTORY_SCANS,1);inc(&CATALOG_ENTRIES,entries as u64)}
pub fn catalog_scope_scan(entries:usize){inc(&CATALOG_SCOPE_SCANS,1);inc(&CATALOG_ENTRIES,entries as u64)}
pub fn x_accel(){inc(&X_ACCEL_RESPONSES,1)}
pub fn share_stream(){inc(&SHARE_STREAM_RESPONSES,1)}
pub fn upload_data_sync(){inc(&UPLOAD_DATA_SYNCS,1)}
pub fn core_event(){inc(&CORE_EVENTS,1)}

pub fn snapshot()->Value{
    json!({
        "v":1,
        "db":{"open_rw":DB_OPEN_RW.load(Ordering::Relaxed),"open_ro":DB_OPEN_RO.load(Ordering::Relaxed)},
        "content_hash":{"hits":CONTENT_HASH_HIT.load(Ordering::Relaxed),"misses":CONTENT_HASH_MISS.load(Ordering::Relaxed),"bytes_read":CONTENT_HASH_BYTES.load(Ordering::Relaxed)},
        "catalog":{"directory_scans":CATALOG_DIRECTORY_SCANS.load(Ordering::Relaxed),"scope_scans":CATALOG_SCOPE_SCANS.load(Ordering::Relaxed),"entries_seen":CATALOG_ENTRIES.load(Ordering::Relaxed),"events":CORE_EVENTS.load(Ordering::Relaxed)},
        "http":{"x_accel_responses":X_ACCEL_RESPONSES.load(Ordering::Relaxed),"share_stream_responses":SHARE_STREAM_RESPONSES.load(Ordering::Relaxed)},
        "durability":{"upload_data_syncs":UPLOAD_DATA_SYNCS.load(Ordering::Relaxed)}
    })
}
