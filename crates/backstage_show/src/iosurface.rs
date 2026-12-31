//! IOSurface textures from another process, copied on the GPU into an OpenGL
//! `GL_TEXTURE_2D` texture that GTK's `GdkGLTextureBuilder` can show.
//!
//! GTK on macOS draws with OpenGL, which can bind an IOSurface only as a
//! `GL_TEXTURE_RECTANGLE` with `GL_BGRA` pixel format, whereas
//! `GdkGLTextureBuilder` expects a normal `GL_TEXTURE_2D`. One GPU-side
//! fullscreen pass bridges the two without touching CPU memory.

use backstage_protocol::mach_ports::SendRight;
use gtk::{gdk, prelude::*};
use objc2_core_foundation::CFRetained;
use objc2_io_surface::IOSurfaceRef;
use std::cell::RefCell;
use std::ffi::{CStr, c_char, c_void};
use std::sync::{Arc, Mutex};

/// Another process's IOSurface.
#[derive(Debug, Clone)]
pub struct SharedTexture {
    surface: Arc<Surface>,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug)]
struct Surface(CFRetained<IOSurfaceRef>);

// SAFETY: `IOSurfaceRef` is a kernel-backed immutable handle whose retain/release
// are atomic.
unsafe impl Send for Surface {}
unsafe impl Sync for Surface {}

/// Opens the IOSurface carried by `port`, deallocates the Mach send right
/// immediately, and checks that its size and element size match.
pub fn lookup(port: SendRight, (width, height): (u32, u32)) -> Result<SharedTexture, String> {
    let surface = IOSurfaceRef::lookup_from_mach_port(port.as_raw());
    drop(port);
    let surface = surface.ok_or("shared IOSurface Mach port could not be opened")?;
    let (w, h, bpe) = (surface.width(), surface.height(), surface.bytes_per_element());
    if (w, h, bpe) != (width as usize, height as usize, 4) {
        return Err(format!("shared IOSurface is {w}x{h} ({bpe} B/px), expected {width}x{height} (4 B/px)"));
    }
    Ok(SharedTexture { surface: Arc::new(Surface(surface)), width, height })
}

type GLenum = u32;
type GLuint = u32;
type GLint = i32;
type GLsizei = i32;
type GLboolean = u8;
type CGLContextObj = *mut c_void;
type CGLError = i32;

const GL_TEXTURE_2D: GLenum = 0x0DE1;
const GL_TEXTURE_RECTANGLE: GLenum = 0x84F5;
const GL_TEXTURE_MIN_FILTER: GLenum = 0x2801;
const GL_TEXTURE_MAG_FILTER: GLenum = 0x2800;
const GL_TEXTURE_WRAP_S: GLenum = 0x2802;
const GL_TEXTURE_WRAP_T: GLenum = 0x2803;
const GL_NEAREST: GLint = 0x2600;
const GL_CLAMP_TO_EDGE: GLint = 0x812F;
const GL_RGBA: GLenum = 0x1908;
const GL_RGBA8: GLint = 0x8058;
const GL_BGRA: GLenum = 0x80E1;
const GL_UNSIGNED_BYTE: GLenum = 0x1401;
const GL_UNSIGNED_INT_8_8_8_8_REV: GLenum = 0x8367;
const GL_FRAMEBUFFER: GLenum = 0x8D40;
const GL_COLOR_ATTACHMENT0: GLenum = 0x8CE0;
const GL_FRAMEBUFFER_COMPLETE: GLenum = 0x8CD5;
const GL_VERTEX_SHADER: GLenum = 0x8B31;
const GL_FRAGMENT_SHADER: GLenum = 0x8B30;
const GL_COMPILE_STATUS: GLenum = 0x8B81;
const GL_LINK_STATUS: GLenum = 0x8B82;
const GL_TRIANGLES: GLenum = 0x0004;
const GL_BLEND: GLenum = 0x0BE2;
const GL_DEPTH_TEST: GLenum = 0x0B71;
const GL_SCISSOR_TEST: GLenum = 0x0C11;
const GL_CULL_FACE: GLenum = 0x0B44;
const GL_TEXTURE0: GLenum = 0x84C0;
const GL_NO_ERROR: GLenum = 0;

#[link(name = "OpenGL", kind = "framework")]
unsafe extern "C" {
    fn CGLGetCurrentContext() -> CGLContextObj;
    fn CGLTexImageIOSurface2D(
        ctx: CGLContextObj,
        target: GLenum,
        internal_format: GLenum,
        width: GLsizei,
        height: GLsizei,
        format: GLenum,
        ty: GLenum,
        io_surface: *mut c_void,
        plane: u32,
    ) -> CGLError;

    fn glGenTextures(n: GLsizei, textures: *mut GLuint);
    fn glDeleteTextures(n: GLsizei, textures: *const GLuint);
    fn glBindTexture(target: GLenum, texture: GLuint);
    fn glActiveTexture(texture: GLenum);
    fn glTexParameteri(target: GLenum, pname: GLenum, param: GLint);
    fn glTexImage2D(
        target: GLenum,
        level: GLint,
        internal_format: GLint,
        width: GLsizei,
        height: GLsizei,
        border: GLint,
        format: GLenum,
        ty: GLenum,
        pixels: *const c_void,
    );
    fn glGenFramebuffers(n: GLsizei, framebuffers: *mut GLuint);
    fn glDeleteFramebuffers(n: GLsizei, framebuffers: *const GLuint);
    fn glBindFramebuffer(target: GLenum, framebuffer: GLuint);
    fn glFramebufferTexture2D(
        target: GLenum,
        attachment: GLenum,
        textarget: GLenum,
        texture: GLuint,
        level: GLint,
    );
    fn glCheckFramebufferStatus(target: GLenum) -> GLenum;
    fn glGenVertexArrays(n: GLsizei, arrays: *mut GLuint);
    fn glDeleteVertexArrays(n: GLsizei, arrays: *const GLuint);
    fn glBindVertexArray(array: GLuint);
    fn glCreateShader(ty: GLenum) -> GLuint;
    fn glShaderSource(shader: GLuint, count: GLsizei, string: *const *const c_char, length: *const GLint);
    fn glCompileShader(shader: GLuint);
    fn glGetShaderiv(shader: GLuint, pname: GLenum, params: *mut GLint);
    fn glGetShaderInfoLog(shader: GLuint, buf_size: GLsizei, length: *mut GLsizei, info_log: *mut c_char);
    fn glDeleteShader(shader: GLuint);
    fn glCreateProgram() -> GLuint;
    fn glAttachShader(program: GLuint, shader: GLuint);
    fn glLinkProgram(program: GLuint);
    fn glGetProgramiv(program: GLuint, pname: GLenum, params: *mut GLint);
    fn glGetProgramInfoLog(program: GLuint, buf_size: GLsizei, length: *mut GLsizei, info_log: *mut c_char);
    fn glDeleteProgram(program: GLuint);
    fn glUseProgram(program: GLuint);
    fn glGetUniformLocation(program: GLuint, name: *const c_char) -> GLint;
    fn glUniform1i(location: GLint, v0: GLint);
    fn glViewport(x: GLint, y: GLint, width: GLsizei, height: GLsizei);
    fn glDisable(cap: GLenum);
    fn glColorMask(r: GLboolean, g: GLboolean, b: GLboolean, a: GLboolean);
    fn glDrawArrays(mode: GLenum, first: GLint, count: GLsizei);
    fn glFinish();
    fn glGetError() -> GLenum;
}

const VERT_SRC: &CStr = c"#version 150 core
void main() {
    vec2 pos = vec2((gl_VertexID == 1) ? 3.0 : -1.0, (gl_VertexID == 2) ? 3.0 : -1.0);
    gl_Position = vec4(pos, 0.0, 1.0);
}
";

// Metal writes RGBA8 bytes; OpenGL on macOS binds IOSurface with GL_BGRA, so
// R and B arrive swapped and `.bgra` restores RGBA order.
const FRAG_SRC: &CStr = c"#version 150 core
uniform sampler2DRect src;
out vec4 color;
void main() {
    color = texture(src, gl_FragCoord.xy).bgra;
}
";

struct Retired {
    width: u32,
    height: u32,
    tex: GLuint,
}

struct Blitter {
    context: gdk::GLContext,
    program: GLuint,
    vao: GLuint,
    fbo: GLuint,
    src_tex: GLuint,
    /// Reusable `GL_TEXTURE_2D` destinations keyed by size, to avoid
    /// reallocating a 33 MB 4K texture on every frame.
    free_dst: Vec<(u32, u32, GLuint)>,
    /// Textures/syncs whose `GdkTexture` has been dropped (possibly from another
    /// thread), waiting to be recycled or deleted while `context` is current.
    retired: Arc<Mutex<Vec<Retired>>>,
}

impl Blitter {
    fn new(display: &gdk::Display) -> Result<Self, String> {
        let context =
            display.create_gl_context().map_err(|e| format!("GTK can't create an OpenGL context: {e}"))?;
        context.set_forward_compatible(true);
        context.realize().map_err(|e| format!("GTK can't realize an OpenGL context: {e}"))?;
        context.make_current();

        // SAFETY: `context` is current on this thread.
        unsafe {
            let program = link_program(VERT_SRC, FRAG_SRC)?;
            let mut vao = 0;
            glGenVertexArrays(1, &mut vao);
            let mut fbo = 0;
            glGenFramebuffers(1, &mut fbo);
            let mut src_tex = 0;
            glGenTextures(1, &mut src_tex);
            glBindTexture(GL_TEXTURE_RECTANGLE, src_tex);
            glTexParameteri(GL_TEXTURE_RECTANGLE, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
            glTexParameteri(GL_TEXTURE_RECTANGLE, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
            glTexParameteri(GL_TEXTURE_RECTANGLE, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
            glTexParameteri(GL_TEXTURE_RECTANGLE, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);

            glUseProgram(program);
            let loc = glGetUniformLocation(program, c"src".as_ptr());
            glUniform1i(loc, 0);

            Ok(Self {
                context,
                program,
                vao,
                fbo,
                src_tex,
                free_dst: Vec::new(),
                retired: Arc::new(Mutex::new(Vec::new())),
            })
        }
    }

    fn drain_retired(&mut self, keep_size: Option<(u32, u32)>) {
        let items: Vec<_> = std::mem::take(&mut *self.retired.lock().unwrap());
        // SAFETY: `self.context` is current on this thread.
        unsafe {
            for item in items {
                if keep_size == Some((item.width, item.height)) && self.free_dst.len() < 4 {
                    self.free_dst.push((item.width, item.height, item.tex));
                } else {
                    glDeleteTextures(1, &item.tex);
                }
            }
            if let Some(size) = keep_size {
                self.free_dst.retain(|&(tw, th, tex)| {
                    if (tw, th) == size {
                        true
                    } else {
                        glDeleteTextures(1, &tex);
                        false
                    }
                });
            } else {
                for (_, _, tex) in self.free_dst.drain(..) {
                    glDeleteTextures(1, &tex);
                }
            }
        }
    }

    fn acquire_dst(&mut self, width: u32, height: u32) -> GLuint {
        if let Some((_, _, tex)) = self.free_dst.pop() {
            return tex;
        }
        let (w, h) = (width as GLsizei, height as GLsizei);
        let mut dst_tex = 0;
        // SAFETY: `self.context` is current on this thread.
        unsafe {
            glGenTextures(1, &mut dst_tex);
            glBindTexture(GL_TEXTURE_2D, dst_tex);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
            glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA8, w, h, 0, GL_RGBA, GL_UNSIGNED_BYTE, std::ptr::null());
        }
        dst_tex
    }

    fn blit(&mut self, surface: &IOSurfaceRef, width: u32, height: u32) -> Result<GLuint, String> {
        self.context.make_current();
        self.drain_retired(Some((width, height)));

        let (w, h) = (width as GLsizei, height as GLsizei);
        // SAFETY: `self.context` is current on this thread and `surface` is a
        // valid live `IOSurfaceRef`.
        unsafe {
            let cgl = CGLGetCurrentContext();
            if cgl.is_null() {
                return Err("GTK's OpenGL context is not backed by CGL".into());
            }
            // Clear any stale error left on the context so `glGetError()` at
            // the end only reports failures from this blit.
            while glGetError() != GL_NO_ERROR {}
            glActiveTexture(GL_TEXTURE0);
            glBindTexture(GL_TEXTURE_RECTANGLE, self.src_tex);
            let surface_ptr = (surface as *const IOSurfaceRef).cast_mut().cast::<c_void>();
            let err = CGLTexImageIOSurface2D(
                cgl,
                GL_TEXTURE_RECTANGLE,
                GL_RGBA,
                w,
                h,
                GL_BGRA,
                GL_UNSIGNED_INT_8_8_8_8_REV,
                surface_ptr,
                0,
            );
            if err != 0 {
                return Err(format!("CGLTexImageIOSurface2D failed with CGLError {err}"));
            }

            let dst_tex = self.acquire_dst(width, height);

            glBindFramebuffer(GL_FRAMEBUFFER, self.fbo);
            glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, dst_tex, 0);
            let status = glCheckFramebufferStatus(GL_FRAMEBUFFER);
            if status != GL_FRAMEBUFFER_COMPLETE {
                glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, 0, 0);
                glBindFramebuffer(GL_FRAMEBUFFER, 0);
                glDeleteTextures(1, &dst_tex);
                return Err(format!("framebuffer incomplete: {status:#x}"));
            }

            glViewport(0, 0, w, h);
            glDisable(GL_BLEND);
            glDisable(GL_DEPTH_TEST);
            glDisable(GL_SCISSOR_TEST);
            glDisable(GL_CULL_FACE);
            glColorMask(1, 1, 1, 1);

            glUseProgram(self.program);
            glBindVertexArray(self.vao);
            glBindTexture(GL_TEXTURE_RECTANGLE, self.src_tex);
            glDrawArrays(GL_TRIANGLES, 0, 3);

            glBindVertexArray(0);
            glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, 0, 0);
            glBindFramebuffer(GL_FRAMEBUFFER, 0);
            glBindTexture(GL_TEXTURE_RECTANGLE, 0);
            glBindTexture(GL_TEXTURE_2D, 0);

            // Wait for the blit to complete before returning: this guarantees
            // OpenGL is done reading the source IOSurface before the stage slot
            // is released (even if GTK drops the GdkTexture unused), and that
            // `dst_tex` is complete for GTK's shared GL context.
            glFinish();

            let gl_err = glGetError();
            if gl_err != GL_NO_ERROR {
                glDeleteTextures(1, &dst_tex);
                return Err(format!("OpenGL error while copying shared frame: {gl_err:#x}"));
            }
            Ok(dst_tex)
        }
    }
}

impl Drop for Blitter {
    fn drop(&mut self) {
        // `BLITTER` is thread-local, so this can run during exit after GTK has
        // closed the display. Skip GL teardown if the display is already gone.
        if gdk::prelude::GLContextExt::display(&self.context).is_none_or(|d| d.is_closed()) {
            return;
        }
        self.context.make_current();
        self.drain_retired(None);
        // SAFETY: `self.context` is current and owns these objects.
        unsafe {
            if !CGLGetCurrentContext().is_null() {
                glDeleteTextures(1, &self.src_tex);
                glDeleteFramebuffers(1, &self.fbo);
                glDeleteVertexArrays(1, &self.vao);
                glDeleteProgram(self.program);
            }
        }
    }
}

unsafe fn compile_shader(ty: GLenum, src: &CStr) -> Result<GLuint, String> {
    unsafe {
        let shader = glCreateShader(ty);
        let ptr = src.as_ptr();
        glShaderSource(shader, 1, &ptr, std::ptr::null());
        glCompileShader(shader);
        let mut ok: GLint = 0;
        glGetShaderiv(shader, GL_COMPILE_STATUS, &mut ok);
        if ok == 0 {
            let mut log = vec![0u8; 512];
            let mut len: GLsizei = 0;
            glGetShaderInfoLog(shader, log.len() as GLsizei, &mut len, log.as_mut_ptr().cast::<c_char>());
            glDeleteShader(shader);
            log.truncate(len.max(0) as usize);
            return Err(format!("GL shader compile failed: {}", String::from_utf8_lossy(&log)));
        }
        Ok(shader)
    }
}

unsafe fn link_program(vert: &CStr, frag: &CStr) -> Result<GLuint, String> {
    unsafe {
        let vs = compile_shader(GL_VERTEX_SHADER, vert)?;
        let fs = match compile_shader(GL_FRAGMENT_SHADER, frag) {
            Ok(s) => s,
            Err(e) => {
                glDeleteShader(vs);
                return Err(e);
            }
        };
        let program = glCreateProgram();
        glAttachShader(program, vs);
        glAttachShader(program, fs);
        glLinkProgram(program);
        glDeleteShader(vs);
        glDeleteShader(fs);
        let mut ok: GLint = 0;
        glGetProgramiv(program, GL_LINK_STATUS, &mut ok);
        if ok == 0 {
            let mut log = vec![0u8; 512];
            let mut len: GLsizei = 0;
            glGetProgramInfoLog(program, log.len() as GLsizei, &mut len, log.as_mut_ptr().cast::<c_char>());
            glDeleteProgram(program);
            log.truncate(len.max(0) as usize);
            return Err(format!("GL program link failed: {}", String::from_utf8_lossy(&log)));
        }
        Ok(program)
    }
}

thread_local! {
    static BLITTER: RefCell<Option<Blitter>> = const { RefCell::new(None) };
}

/// Copies `texture` on the GPU into a `GL_TEXTURE_2D` for GTK on `display`,
/// and calls `released` once OpenGL has finished reading the source IOSurface
/// (including after a post-draw error).
pub fn show(
    display: &gdk::Display,
    texture: &SharedTexture,
    released: impl FnOnce() + Send + 'static,
) -> Result<gdk::Texture, String> {
    BLITTER.with(|cell| {
        let mut slot = cell.borrow_mut();
        let needs_new = slot
            .as_ref()
            .is_none_or(|b| gdk::prelude::GLContextExt::display(&b.context).as_ref() != Some(display));
        if needs_new {
            *slot = Some(Blitter::new(display)?);
        }
        let blitter = slot.as_mut().unwrap();
        let (width, height) = (texture.width, texture.height);
        let result = blitter.blit(&texture.surface.0, width, height);
        // `blit()` calls `glFinish()` before returning, so the stage slot may
        // be reused safely right away whether it succeeded or failed after draw.
        released();
        let dst_tex = result?;
        let retired = blitter.retired.clone();
        let builder = gdk::GLTextureBuilder::new()
            .set_context(Some(&blitter.context))
            .set_id(dst_tex)
            .set_width(width as i32)
            .set_height(height as i32)
            .set_format(gdk::MemoryFormat::R8g8b8a8);
        // SAFETY: `dst_tex` is a complete, valid texture owned by `blitter`'s
        // shared GL context, and is retired only after GTK calls the destroy
        // callback below.
        let made = unsafe {
            builder.build_with_release_func(move || {
                retired.lock().unwrap().push(Retired { width, height, tex: dst_tex });
            })
        };
        Ok(made)
    })
}
