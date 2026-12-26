//! Exercise the first connection in a fresh process. Other tests must not
//! warm SQLite up before all workers reach the barrier.
use spoke_store::Store;
use std::sync::Barrier;

#[test]
fn independent_profiles_can_start_at_the_same_time() {
    const COUNT: u8 = 8;
    let ready = Barrier::new(COUNT.into());
    std::thread::scope(|scope| {
        let workers = (1..=COUNT)
            .map(|n| {
                let ready = &ready;
                let dir = tempfile::tempdir().unwrap();
                scope.spawn(move || {
                    ready.wait();
                    let key = [n; 32];
                    drop(Store::open(dir.path(), &key)?);
                    drop(Store::open(dir.path(), &key)?);
                    Ok::<_, spoke_store::Error>(())
                })
            })
            .collect::<Vec<_>>();
        for worker in workers {
            worker.join().unwrap().unwrap();
        }
    });
}
