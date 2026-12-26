mod http;
mod quotes;
mod routes;

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, TcpListener};
use std::sync::LazyLock;

use quotes::QUOTES;

unsafe extern "C" {
    fn signal(signum: i32, handler: extern "C" fn(i32)) -> usize;
    fn _exit(status: i32) -> !;
}

extern "C" fn stop(_: i32) {
    // SAFETY: _exit is async-signal-safe.
    unsafe { _exit(0) }
}

fn main() -> io::Result<()> {
    // The kernel ignores SIGINT (2) and SIGTERM (15) for PID 1 unless they are handled.
    // SAFETY: the handler only calls an async-signal-safe function.
    unsafe {
        signal(2, stop);
        signal(15, stop);
    }
    LazyLock::force(&QUOTES);
    let any: [(IpAddr, u16); 2] = [
        (Ipv6Addr::UNSPECIFIED.into(), 80),
        (Ipv4Addr::UNSPECIFIED.into(), 80),
    ];
    let listener = TcpListener::bind(any.map(Into::into).as_slice())?;
    println!("Serving {} quotes on port 80", QUOTES.len());
    http::serve(&listener);
    Ok(())
}
