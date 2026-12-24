//! Try the handoff without the app. This plays the app's part with a made-up conversation. It
//! shows what would be shared, asks you to approve it, and prints the draft that comes back.
//!
//!     cargo build -p spoke-handoff
//!     cargo run -p spoke-handoff --example simulated_host
#[path = "../tests/support/sample.rs"]
#[allow(dead_code)]
mod sample;

use sample::{Records, sample};
use spoke_handoff::{Host, Phase, setup_command};
use std::{io::stdin, thread::sleep, time::Duration};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let records = Records::new(sample());
    let host = Host::new(records.clone());
    let preview = host.preview(&records.now(), None)?;
    println!("{}", serde_json::to_string_pretty(&preview)?);
    println!("\nShare this once with a Claude Code session you run? Type yes to approve.");
    let mut answer = String::new();
    stdin().read_line(&mut answer)?;
    if answer.trim() != "yes" {
        return Ok(());
    }

    let mut last = host.approve(preview.id, &records.now())?;
    println!("Approved for {} seconds.", last.expires_in);
    let program = format!("spoke-handoff{}", std::env::consts::EXE_SUFFIX);
    let example = std::env::current_exe()?;
    if let Some(command) = example
        .ancestors()
        .nth(2)
        .and_then(|dir| setup_command(&dir.join(program)))
    {
        println!("If Claude Code does not know Spoke yet, run this yourself:\n  {command}");
    }
    println!("Then ask it: Use spoke to draft a reply that accepts the quote.");
    while matches!(last.phase, Phase::Waiting | Phase::Read) {
        sleep(Duration::from_millis(100));
        let status = host.status();
        if status.phase != last.phase {
            println!("{:?}", status.phase);
        }
        last = status;
    }
    if let Some(proposal) = host.take() {
        proposal.check(&records.now())?;
        println!("\n{}", proposal.text);
    }
    Ok(())
}
