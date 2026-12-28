#![cfg_attr(not(test), windows_subsystem = "windows")]

mod win;

fn main() {
    if std::env::args().any(|arg| arg == "--check") {
        return check();
    }
    win::run();
}

/// Prints a few readings and both quotas without opening the widget.
fn check() {
    let mut sampler = itana::stats::Sampler::default();
    println!("{}", itana::stats::cpu_name());
    for _ in 0..5 {
        std::thread::sleep(std::time::Duration::from_secs(1));
        let sample = sampler.read();
        let gb = |bytes: u64| bytes as f64 / (1u64 << 30) as f64;
        print!("CPU {:.1}%  RAM {:.2}/{:.2} GB", sample.cpu, gb(sample.ram_used), gb(sample.ram_total));
        for gpu in sample.gpus {
            let (used, total) = (gb(gpu.memory_used), gb(gpu.memory_total));
            print!("  | {} {:.1}% {used:.2}/{total:.2} GB", gpu.name, gpu.load);
        }
        println!();
    }
    let settings = itana::config::Settings::load();
    for service in itana::quota::Service::ALL {
        match itana::providers::read(service, &settings).result {
            Ok(limits) => limits.iter().for_each(|l| println!("{} {}: {:.0}% left", service.name(), l.label, l.left)),
            Err(problem) => println!("{}: {} ({problem:?})", service.name(), problem.message(service)),
        }
    }
    for module in itana::games::folder().iter().flat_map(|folder| itana::games::modules(folder)) {
        println!("{}: {:?}", module.display(), itana::games::read(&module));
    }
}
