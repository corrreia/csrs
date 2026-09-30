//! Reload stress test: uses thread-locals with destructors, a background
//! thread and heap allocations on every load. Reloading it many times must
//! keep memory bounded and unmap old copies.
use std::cell::RefCell;

use csrs::prelude::*;

plugin! { name: "Stress", author: "csrs", description: "hot-reload stress test" }

struct Noisy(Vec<u8>);
impl Drop for Noisy {
    fn drop(&mut self) {}
}

thread_local! {
    static BIG: RefCell<Noisy> = RefCell::new(Noisy(vec![1u8; 256 * 1024]));
    static NAME: String = std::thread::current().name().unwrap_or("?").to_string();
}

#[on_load]
fn load(ctx: &mut Ctx) -> Result<()> {
    BIG.with(|b| b.borrow_mut().0[0] = 2);
    NAME.with(|n| n.len());
    let n = ctx.kv().incr("loads")?;
    ctx.spawn(|| {
        let _local = vec![0u8; 64 * 1024];
        while !csrs::shutting_down() {
            std::thread::sleep(Duration::from_millis(5));
        }
    });
    if n % 100 == 0 {
        info!("stress load #{n}");
    }
    Ok(())
}
