use anyhow::{bail,Result};
use once_cell::sync::Lazy;
use serde_json::{json,Value};
use std::{sync::{atomic::{AtomicU64,Ordering},Arc},time::Duration};
use tokio::{sync::{OwnedSemaphorePermit,Semaphore},time::timeout};

fn parallelism()->usize{std::thread::available_parallelism().map(|v|v.get()).unwrap_or(2).max(2)}
fn configured(name:&str,default:usize)->usize{std::env::var(name).ok().and_then(|v|v.parse::<usize>().ok()).unwrap_or(default).clamp(1,256)}
static LATENCY:Lazy<Arc<Semaphore>>=Lazy::new(||Arc::new(Semaphore::new(configured("NAS_SCHED_LATENCY",parallelism().max(4)))));
static INTERACTIVE:Lazy<Arc<Semaphore>>=Lazy::new(||Arc::new(Semaphore::new(configured("NAS_SCHED_INTERACTIVE",parallelism().max(4)))));
static BACKGROUND_IO:Lazy<Arc<Semaphore>>=Lazy::new(||Arc::new(Semaphore::new(configured("NAS_SCHED_BACKGROUND_IO",parallelism().div_ceil(2)))));
static BACKGROUND_CPU:Lazy<Arc<Semaphore>>=Lazy::new(||Arc::new(Semaphore::new(configured("NAS_SCHED_BACKGROUND_CPU",parallelism().saturating_sub(1).max(1)))));
static MAINTENANCE:Lazy<Arc<Semaphore>>=Lazy::new(||Arc::new(Semaphore::new(configured("NAS_SCHED_MAINTENANCE",1))));

#[derive(Default)]struct Metrics{acquired:AtomicU64,rejected:AtomicU64,wait_us:AtomicU64}
static M_LATENCY:Lazy<Metrics>=Lazy::new(Metrics::default);static M_INTERACTIVE:Lazy<Metrics>=Lazy::new(Metrics::default);static M_BG_IO:Lazy<Metrics>=Lazy::new(Metrics::default);static M_BG_CPU:Lazy<Metrics>=Lazy::new(Metrics::default);static M_MAINT:Lazy<Metrics>=Lazy::new(Metrics::default);

async fn acquire(sem:&Arc<Semaphore>,metrics:&Metrics,wait:Duration,code:&str)->Result<OwnedSemaphorePermit>{let started=std::time::Instant::now();match timeout(wait,Arc::clone(sem).acquire_owned()).await{Ok(Ok(permit))=>{metrics.acquired.fetch_add(1,Ordering::Relaxed);metrics.wait_us.fetch_add(u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX),Ordering::Relaxed);Ok(permit)},_=>{metrics.rejected.fetch_add(1,Ordering::Relaxed);bail!("{}",code)}}}
pub async fn latency_critical(wait:Duration)->Result<OwnedSemaphorePermit>{acquire(&LATENCY,&M_LATENCY,wait,"scheduler-latency-busy").await}
pub async fn interactive(wait:Duration)->Result<OwnedSemaphorePermit>{acquire(&INTERACTIVE,&M_INTERACTIVE,wait,"scheduler-interactive-busy").await}
pub async fn background_io(wait:Duration)->Result<OwnedSemaphorePermit>{acquire(&BACKGROUND_IO,&M_BG_IO,wait,"scheduler-background-io-busy").await}
pub async fn background_cpu(wait:Duration)->Result<OwnedSemaphorePermit>{acquire(&BACKGROUND_CPU,&M_BG_CPU,wait,"scheduler-background-cpu-busy").await}
pub async fn maintenance(wait:Duration)->Result<OwnedSemaphorePermit>{acquire(&MAINTENANCE,&M_MAINT,wait,"scheduler-maintenance-busy").await}

fn metric(sem:&Semaphore,m:&Metrics,capacity:usize)->Value{let acquired=m.acquired.load(Ordering::Relaxed);json!({"capacity":capacity,"available":sem.available_permits(),"active":capacity.saturating_sub(sem.available_permits()),"acquired":acquired,"rejected":m.rejected.load(Ordering::Relaxed),"wait_ms_total":m.wait_us.load(Ordering::Relaxed) as f64/1000.0,"wait_ms_mean":if acquired==0{0.0}else{m.wait_us.load(Ordering::Relaxed) as f64/acquired as f64/1000.0}})}
pub fn snapshot()->Value{let p=parallelism();let l=configured("NAS_SCHED_LATENCY",p.max(4));let i=configured("NAS_SCHED_INTERACTIVE",p.max(4));let bio=configured("NAS_SCHED_BACKGROUND_IO",p.div_ceil(2));let bc=configured("NAS_SCHED_BACKGROUND_CPU",p.saturating_sub(1).max(1));let m=configured("NAS_SCHED_MAINTENANCE",1);json!({"v":2,"latency_critical":metric(&LATENCY,&M_LATENCY,l),"interactive":metric(&INTERACTIVE,&M_INTERACTIVE,i),"background_io":metric(&BACKGROUND_IO,&M_BG_IO,bio),"background_cpu":metric(&BACKGROUND_CPU,&M_BG_CPU,bc),"maintenance":metric(&MAINTENANCE,&M_MAINT,m)})}

#[cfg(test)]mod tests{use super::*;#[tokio::test]async fn maintenance_backpressure_rejects_second_waiter(){let first=maintenance(Duration::from_millis(10)).await.unwrap();let second=maintenance(Duration::from_millis(1)).await;assert!(second.is_err());drop(first);assert!(maintenance(Duration::from_millis(10)).await.is_ok());}}
