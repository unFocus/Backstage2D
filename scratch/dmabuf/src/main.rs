mod export; mod stage; mod wire;
use gtk::{gdk, glib, prelude::*};
use std::{cell::{Cell, RefCell}, collections::HashMap, os::fd::{AsRawFd, OwnedFd}, process::{Child, Command, Stdio}, rc::Rc, sync::Arc, time::{Duration, Instant}};
const FOURCC: u32 = u32::from_le_bytes(*b"AB24");
struct Buf { fd: Arc<OwnedFd>, w: u32, h: u32, modifier: u64, planes: Vec<(u32, u32)> }

fn texture(display: &gdk::Display, b: &Buf, released: impl FnOnce() + Send + 'static) -> Result<gdk::Texture, glib::Error> {
    let mut t = gdk::DmabufTextureBuilder::new().set_display(display).set_width(b.w).set_height(b.h)
        .set_fourcc(FOURCC).set_modifier(b.modifier).set_n_planes(b.planes.len() as u32);
    for (i, p) in b.planes.iter().enumerate() {
        t = t.set_offset(i as u32, p.0).set_stride(i as u32, p.1);
        t = unsafe { t.set_fd(i as u32, b.fd.as_raw_fd()) };
    }
    let keep = b.fd.clone();
    unsafe { t.build_with_release_func(move || { drop(keep); released() }) }
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("stage") { return stage::main(); }
    let app = gtk::Application::new(None::<&str>, gtk::gio::ApplicationFlags::NON_UNIQUE);
    app.connect_activate(|app| {
        let picture = gtk::Picture::new(); picture.set_content_fit(gtk::ContentFit::Fill); picture.set_can_shrink(true);
        let child: gtk::Widget = if std::env::var_os("OFFLOAD").is_some() { gtk::GraphicsOffload::new(Some(&picture)).upcast() } else { picture.clone().upcast() };
        child.set_hexpand(true); child.set_vexpand(true);
        let boxed = gtk::Box::new(gtk::Orientation::Vertical, 0);
        boxed.append(&gtk::Label::new(Some("frames from another process"))); boxed.append(&child);
        let win = gtk::ApplicationWindow::builder().application(app).default_width(std::env::var("W").map_or(1000, |v| v.parse().unwrap())).default_height(std::env::var("H").map_or(700, |v| v.parse().unwrap())).child(&boxed).build();
        win.present();
        let display = gtk::prelude::WidgetExt::display(&win);
        let mods: Vec<u64> = { let f = display.dmabuf_formats(); (0..f.n_formats()).map(|i| f.format(i)).filter(|f| f.0 == FOURCC).map(|f| f.1).collect() };
        println!("GTK {} takes AB24 modifiers {:x?}", win.renderer().map(|r| r.type_().name().to_string()).unwrap_or_default(), mods);
        let clock = win.frame_clock().unwrap();
        let start = Rc::new(Cell::new(Instant::now())); let paints = Rc::new(RefCell::new(vec![]));
        let s = start.clone(); clock.connect_before_paint(move |_| s.set(Instant::now()));
        clock.connect_after_paint(move |_| { let mut p = paints.borrow_mut(); p.push(start.get().elapsed().as_secs_f64() * 1e3);
            if p.len() == 300 { p.sort_by(f64::total_cmp); println!("GTK paint ms median {:.2} p95 {:.2}", p[150], p[285]); p.clear(); } });
        run(win, picture, mods, 1);
    });
    app.run_with_args::<&str>(&[]);
}

fn start() -> (Child, Arc<OwnedFd>) {
    let (ours, theirs) = wire::pair();
    let c = Command::new(std::env::current_exe().unwrap()).arg("stage").stdin(Stdio::from(theirs)).spawn().unwrap();
    (c, Arc::new(ours))
}

fn run(win: gtk::ApplicationWindow, picture: gtk::Picture, mods: Vec<u64>, session: u32) {
    let (mut child, sock) = start();
    let (tx, rx) = std::sync::mpsc::channel();
    let s = sock.clone(); std::thread::spawn(move || while let Some(m) = wire::recv(&*s) { if tx.send(m).is_err() { return } });
    let mut bufs: HashMap<(u64, u64), Buf> = HashMap::new();
    let (mut generation, mut size, mut shown, mut t0) = (0, (0, 0), 0u32, Instant::now());
    let (secs, display) = (Instant::now(), gtk::prelude::WidgetExt::display(&win));
    let kill = std::env::var("KILL").ok().and_then(|k| k.parse::<f32>().ok());
    let resize = std::env::var_os("RESIZE").is_some();
    let mut killed = false; let mut checked = 0;
    glib::timeout_add_local(Duration::from_millis(1), move || {
        let now = (picture.width() as u32 * win.scale_factor() as u32, picture.height() as u32 * win.scale_factor() as u32);
        if resize && shown % 5 == 4 { win.set_default_size(700 + (shown as i32 * 37) % 600, 500 + (shown as i32 * 23) % 400); }
        if now != size && now.0 > 0 && now.1 > 0 {
            size = now; generation += 1;
            let mut m = vec![0, generation, now.0 as u64, now.1 as u64]; m.extend(&mods);
            let _ = wire::send(&*sock, &m, &[]);
        }
        loop { match rx.try_recv() {
            Ok((m, mut fds)) if m[0] == 0 => {
                if bufs.keys().any(|k| k.0 != m[1]) { bufs.clear(); }
                bufs.insert((m[1], m[2]), Buf { fd: Arc::new(fds.remove(0)), w: m[3] as u32, h: m[4] as u32, modifier: m[5], planes: m[7..].chunks(2).map(|c| (c[0] as u32, c[1] as u32)).collect() });
            }
            Ok((m, _)) => {
                let Some(b) = bufs.get(&(m[1], m[2])) else { continue };
                let (s, g, i) = (sock.clone(), m[1], m[2]);
                match texture(&display, b, move || { let _ = wire::send(&*s, &[1, g, i], &[]); }) {
                    Ok(t) => {
                        if checked < 5 || (resize && shown % 20 == 0) { checked += 1; check(&t); }
                        picture.set_paintable(Some(&t)); shown += 1;
                    }
                    Err(e) => { println!("GTK refused: {e}"); let _ = wire::send(&*sock, &[1, g, i], &[]); }
                }
                if t0.elapsed() > Duration::from_secs(2) { println!("GTK session {session} shown {shown} total, last size {size:?} gen {generation}"); t0 = Instant::now(); }
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => break,
            Err(_) => {
                println!("GTK stage gone: {:?}; its last frame stays up", child.wait());
                if session < 3 && killed { let (w, p, m) = (win.clone(), picture.clone(), mods.clone()); glib::timeout_add_local_once(Duration::from_millis(500), move || run(w, p, m, session + 1)); }
                return glib::ControlFlow::Break;
            }
        } }
        if let Some(k) = kill && !killed && secs.elapsed().as_secs_f32() > k { killed = true; child.kill().unwrap(); }
        glib::ControlFlow::Continue
    });
}

/// Reads the texture back through GTK and checks the stage's pattern.
fn check(t: &gdk::Texture) {
    let (w, h) = (t.width() as usize, t.height() as usize);
    let mut d = gdk::TextureDownloader::new(t); d.set_format(gdk::MemoryFormat::R8g8b8a8);
    let (bytes, stride) = d.download_bytes();
    let at = |x: usize, y: usize| { let o = y * stride + x * 4; [bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]] };
    let near = |a: [u8; 4], b: [u8; 4]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 1);
    let ok = near(at(2, 2), [255, 128, 0, 255]) && near(at(w - 3, 2), [51, 102, 204, 255]) && near(at(2, h - 3), [51, 102, 204, 255]);
    println!("GTK check {w}x{h} {} {:?} {:?}", if ok { "OK" } else { "WRONG" }, at(2, 2), at(w - 3, 2));
}
