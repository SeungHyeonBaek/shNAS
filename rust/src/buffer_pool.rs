use crate::perf;
use std::cell::RefCell;

const MAX_RETAINED: usize = 4 * 1024 * 1024;
thread_local! {static BUFFER:RefCell<Vec<u8>>=const{RefCell::new(Vec::new())};}

/// Reuse one thread-local byte buffer for synchronous I/O hot paths.
///
/// The buffer is zeroed before the borrow is released, so file/Vault plaintext
/// is not retained between operations. Oversized requests use an ephemeral Vec
/// and are also zeroed before drop. The helper is intentionally synchronous and
/// non-reentrant; callers should not invoke it recursively.
pub fn with_zeroed<R>(size: usize, operation: impl FnOnce(&mut [u8]) -> R) -> R {
    let size = size.max(4096);
    perf::buffer_lease();
    if size > MAX_RETAINED {
        let mut buffer = vec![0u8; size];
        perf::buffer_grow();
        let result = operation(&mut buffer);
        buffer.fill(0);
        perf::buffer_zeroed(size as u64);
        return result;
    }
    BUFFER.with(|slot| {
        let mut buffer = slot.borrow_mut();
        if buffer.len() < size {
            buffer.resize(size, 0);
            perf::buffer_grow()
        }
        let result = operation(&mut buffer[..size]);
        buffer[..size].fill(0);
        perf::buffer_zeroed(size as u64);
        result
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retained_buffer_is_zeroed_between_leases() {
        with_zeroed(8192, |buf| buf.fill(0xaa));
        with_zeroed(8192, |buf| assert!(buf.iter().all(|v| *v == 0)));
    }
}
