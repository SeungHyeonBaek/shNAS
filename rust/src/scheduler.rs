use anyhow::Result;
use once_cell::sync::Lazy;
use serde_json::{json, Value};
use std::{sync::Arc, time::Duration};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

fn parallelism()->usize{std::thread::available_parallelism().map(|v|v.get()).unwrap_or(2).max(1)}
fn env_slots(name:&str,default:usize)->usize{std::env::var(name).ok().and_then(|v|v.parse::<usize>().ok()).unwrap_or(default).clamp(1,256)}

static INTERACTIVE_CAP:Lazy<usize>=Lazy::new(||env_slots("NAS_SCHED_INTERACTIVE",parallelism().max(2)));
static BACKGROUND_IO_CAP:Lazy<usize>=Lazy::new(||env_slots("NAS_SCHED_BACKGROUND_IO",parallelism().div_ceil(2).max(1)));
static BACKGROUND_CPU_CAP:Lazy<usize>=Lazy::new(||env_slots("NAS_SCHED_BACKGROUND_CPU",parallelism().div_ceil(2).max(1)));
static INTERACTIVE:Lazy<Arc<Semaphore>>=Lazy::new(||Arc::new(Semaphore::new(*INTERACTIVE_CAP)));
static BACKGROUND_IO:Lazy<Arc<Semaphore>>=Lazy::new(||Arc::new(Semaphore::new(*BACKGROUND_IO_CAP)));
static BACKGROUND_CPU:Lazy<Arc<Semaphore>>=Lazy::new(||Arc::new(Semaphore::new(*BACKGROUND_CPU_CAP)));

async fn acquire(pool:&Lazy<Arc<Semaphore>>,timeout:Duration,error:&'static str)->Result<OwnedSemaphorePermit>{
    tokio::time::timeout(timeout,Arc::clone(&*pool).acquire_owned()).await.map_err(|_|anyhow::anyhow!(error))?.map_err(|_|anyhow::anyhow!(error))
}
pub async fn interactive(timeout:Duration)->Result<OwnedSemaphorePermit>{acquire(&INTERACTIVE,timeout,"scheduler-interactive-busy").await}
pub async fn background_io(timeout:Duration)->Result<OwnedSemaphorePermit>{acquire(&BACKGROUND_IO,timeout,"scheduler-background-io-busy").await}
pub async fn background_cpu(timeout:Duration)->Result<OwnedSemaphorePermit>{acquire(&BACKGROUND_CPU,timeout,"scheduler-background-cpu-busy").await}

pub fn snapshot()->Value{json!({
    "interactive":{"capacity":*INTERACTIVE_CAP,"available":INTERACTIVE.available_permits()},
    "background_io":{"capacity":*BACKGROUND_IO_CAP,"available":BACKGROUND_IO.available_permits()},
    "background_cpu":{"capacity":*BACKGROUND_CPU_CAP,"available":BACKGROUND_CPU.available_permits()}
})}

#[cfg(test)]
mod tests{
    use super::*;
    #[tokio::test]
    async fn pools_acquire_and_release(){let permit=background_io(Duration::from_secs(1)).await.unwrap();assert!(BACKGROUND_IO.available_permits()<*BACKGROUND_IO_CAP);drop(permit);assert_eq!(BACKGROUND_IO.available_permits(),*BACKGROUND_IO_CAP);}
}
