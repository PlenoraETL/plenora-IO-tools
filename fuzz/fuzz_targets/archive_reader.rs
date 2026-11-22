#![no_main]
use libfuzzer_sys::fuzz_target;
use plenora_io_core::{elenca_archivio, LimitiArchivio, ReadOptions, Sorgente};
use plenora_io_model::budget::PipelineBudget;
fuzz_target!(|data: &[u8]| {
    let src = Sorgente::byte("fuzz.zip", data.to_vec());
    let Ok(limits) = LimitiArchivio::nuovi(32, 262_144, 64) else {
        return;
    };
    if let Ok(entries) = elenca_archivio(&src, &limits) {
        if let Ok(bundle) = PipelineBudget::builder().build() {
            let opts = ReadOptions::from_read_parts(bundle.into_read_parts());
            for entry in entries.into_iter().filter(|e| !e.directory) {
                let _ = plenora_io_core::archivio::leggi_voce(&src, &entry.nome, &limits, &opts);
            }
        }
    }
});
