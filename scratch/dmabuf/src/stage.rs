use crate::{export::*, wire};
use std::{sync::mpsc, time::{Duration, Instant}};
const POOL: usize = 4;
pub fn main() {
    let sock = std::sync::Arc::new(rustix::io::fcntl_dupfd_cloexec(std::io::stdin(), 3).unwrap());
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: std::env::var_os("SOFT").is_some(), ..Default::default() })).unwrap();
    println!("STAGE pid {} on {}", std::process::id(), adapter.get_info().name);
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(
        "@vertex fn v(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f { return vec4f(f32(i & 1u) * 4. - 1., f32(i >> 1u) * 4. - 1., 0., 1.); }
         @fragment fn f() -> @location(0) vec4f { return vec4f(1., 0.5, 0., 1.); }".into()) });
    let pipe = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor { label: None, layout: None,
        vertex: wgpu::VertexState { module: &shader, entry_point: None, compilation_options: Default::default(), buffers: &[] },
        fragment: Some(wgpu::FragmentState { module: &shader, entry_point: None, compilation_options: Default::default(), targets: &[Some(FORMAT.into())] }),
        primitive: Default::default(), depth_stencil: None, multisample: Default::default(), multiview_mask: None, cache: None });
    let (tx, rx) = mpsc::channel();
    let s = sock.clone();
    std::thread::spawn(move || while let Some((w, _)) = wire::recv(&*s) { let _ = tx.send(w); });
    let (mut pool, mut free, mut generation, mut n): (Vec<Exported>, Vec<bool>, u64, u64) = (vec![], vec![], 0, 0);
    let mut next = Instant::now();
    let (mut starved, mut times) = (0, vec![]);
    loop {
        match rx.recv_timeout(next.saturating_duration_since(Instant::now())) {
            Ok(m) if m[0] == 0 => { // size: generation, w, h, modifiers..
                generation = m[1];
                let size = (m[2] as u32, m[3] as u32);
                let t = Instant::now();
                pool = match (0..POOL).map(|_| export(&device, &m[4..], size)).collect() { Ok(p) => p, Err(e) => { println!("STAGE cannot share: {e}"); std::process::exit(3) } };
                free = vec![true; POOL];
                println!("STAGE pool {size:?} modifier {:#x} planes {:?} in {:?}", pool[0].modifier, pool[0].planes, t.elapsed());
                for (i, b) in pool.iter().enumerate() {
                    let mut w = vec![0, generation, i as u64, m[2], m[3], b.modifier, b.planes.len() as u64];
                    for p in &b.planes { w.extend([p.0, p.1]); }
                    wire::send(&*sock, &w, &[std::os::fd::AsFd::as_fd(&b.fd)]).unwrap();
                }
                continue;
            }
            Ok(m) => { if m[1] == generation { free[m[2] as usize] = true; } continue }
            Err(mpsc::RecvTimeoutError::Disconnected) => { println!("STAGE editor gone, starved {starved}"); return }
            Err(_) => {}
        }
        next += Duration::from_micros(16_667);
        if pool.is_empty() { continue }
        let Some(i) = free.iter().position(|f| *f) else { starved += 1; continue };
        free[i] = false; n += 1;
        let t = Instant::now();
        let (tex, view) = (&pool[i].texture, pool[i].texture.create_view(&Default::default()));
        let (w, h) = (tex.width(), tex.height());
        let mut enc = device.create_command_encoder(&Default::default());
        { let mut p = enc.begin_render_pass(&wgpu::RenderPassDescriptor { color_attachments: &[Some(wgpu::RenderPassColorAttachment {
              view: &view, depth_slice: None, resolve_target: None,
              ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.2, g: 0.4, b: 0.8, a: 1. }), store: wgpu::StoreOp::Store } })], ..Default::default() });
          p.set_pipeline(&pipe);
          p.set_scissor_rect(0, 0, w / 4, h / 4); p.draw(0..3, 0..1);
          p.set_scissor_rect((n * 8 % (w as u64 - 20)) as u32, h / 2, 20, h / 4); p.draw(0..3, 0..1); }
        queue.submit([enc.finish()]);
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        times.push(t.elapsed().as_secs_f64() * 1e3);
        if times.len() == 300 { times.sort_by(f64::total_cmp); println!("STAGE draw+wait ms median {:.2} p95 {:.2} starved {starved}", times[150], times[285]); times.clear(); }
        if wire::send(&*sock, &[1, generation, i as u64, n], &[]).is_err() { return }
    }
}
