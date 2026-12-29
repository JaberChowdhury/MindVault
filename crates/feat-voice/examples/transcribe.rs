//! Test harness: `transcribe <model-dir> <en|bn> <file.wav>`
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stdout)]
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let language = if args[2] == "bn" {
        feat_voice::Language::Bengali
    } else {
        feat_voice::Language::English
    };
    let started = std::time::Instant::now();
    let text = feat_voice::transcribe_wav_file(
        std::path::Path::new(&args[1]),
        language,
        std::path::Path::new(&args[3]),
    )
    .unwrap();
    println!("{text}");
    println!("[{:.2}s]", started.elapsed().as_secs_f32());
}
