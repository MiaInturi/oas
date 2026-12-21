use std::{env, fs, time::Instant};

use anyhow::{Context, Result, ensure};
use rayon::ThreadPoolBuilder;

fn main() -> Result<()> {
    let mut args = env::args().skip(1);
    let path = args.next().context("Expected a ZIP file and a root path")?;
    let root = args
        .next()
        .context("Expected the root path inside the ZIP")?;
    let archive = fs::read(path)?;
    let serial = ThreadPoolBuilder::new().num_threads(1).build()?;
    let parallel = ThreadPoolBuilder::new().build()?;
    let mut samples = [Vec::new(), Vec::new()];
    let mut order = [(0, &serial), (1, &parallel)];

    for run in 0..24 {
        order.reverse();
        let mut previous = None;
        for (index, pool) in order {
            let (elapsed, json) = pool.install(|| -> Result<_> {
                let start = Instant::now();
                let document = oas_bundler::bundle_archive(&archive, &root)?;
                Ok((start.elapsed(), serde_json::to_vec(&document)?))
            })?;
            if let Some(other) = previous {
                ensure!(json == other, "Bundle results differ");
            }
            previous = Some(json);
            if run >= 3 {
                samples[index].push(elapsed);
            }
        }
    }

    let [single, multi] = samples.map(|mut times| {
        times.sort_unstable();
        times[times.len() / 2].as_secs_f64() * 1000.0
    });
    println!(
        "Median of 21 runs: serial {single:.2} ms, parallel {multi:.2} ms ({:.2}x)",
        single / multi
    );
    Ok(())
}
