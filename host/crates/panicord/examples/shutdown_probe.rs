//! Call the shutdown probe repeatedly and count the answers (debugging aid).
fn main() {
    let n: usize = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(200);
    let (mut no, mut yes, mut err) = (0, 0, vec![]);
    for _ in 0..n {
        match panicord::shutdown::systemd() {
            Ok(false) => no += 1,
            Ok(true) => yes += 1,
            Err(e) => err.push(e.to_string()),
        }
    }
    err.sort();
    err.dedup();
    println!("not shutting down {no}, shutting down {yes}, errors {:?}", err);
}
