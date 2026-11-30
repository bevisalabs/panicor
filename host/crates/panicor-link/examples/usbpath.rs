//! Print the USB path of a tty: `cargo run -p panicor-link --example usbpath -- /dev/ttyACM0`.
fn main() {
    let dev = std::env::args().nth(1).unwrap_or_else(|| "/dev/ttyACM0".into());
    match panicor_link::usbpath::UsbPath::of_tty(std::path::Path::new(&dev)) {
        Ok(p) => {
            println!("{}", p.pinned());
            for l in p.diagram() {
                println!("{l}");
            }
        }
        Err(e) => eprintln!("{e}"),
    }
}
