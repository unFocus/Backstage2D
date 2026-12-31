//! Direct3D 12 textures, which GTK 4.20 and later can show.

use gtk::{gdk, glib};
use std::ffi::c_void;
use std::os::windows::io::{AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle};
use windows::Win32::Foundation::{
    DUPLICATE_CLOSE_SOURCE, DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, LUID,
};
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12CreateDevice, ID3D12Device, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory4};
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::core::Interface;

/// Opens another process's textures on one GPU.
#[derive(Debug)]
pub struct Reader(ID3D12Device);

/// Another process's texture.
#[derive(Debug, Clone)]
pub struct SharedTexture {
    resource: ID3D12Resource,
    pub width: u32,
    pub height: u32,
}

impl Reader {
    /// `gpu`: its number, [`Gpu::luid`](crate::Gpu::luid).
    pub fn new(gpu: u64) -> Result<Self, String> {
        let luid = LUID { LowPart: gpu as u32, HighPart: (gpu >> 32) as i32 };
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: `device` outlives the call.
        unsafe {
            CreateDXGIFactory1::<IDXGIFactory4>()
                .and_then(|factory| factory.EnumAdapterByLuid::<IDXGIAdapter1>(luid))
                .and_then(|adapter| D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device))
        }
        .map_err(|e| format!("opening GPU {gpu:#x}: {e}"))?;
        device.map(Self).ok_or_else(|| format!("GPU {gpu:#x} has no Direct3D 12"))
    }

    /// Takes over the texture whose handle is `number` in `process`, where that
    /// closes the handle. The error says why it can't be shown.
    pub fn take(
        &self,
        process: BorrowedHandle,
        number: u64,
        (width, height): (u32, u32),
    ) -> Result<SharedTexture, String> {
        let mut handle = HANDLE::default();
        let mut resource: Option<ID3D12Resource> = None;
        // SAFETY: `process` is open, a wrong `number` fails, the new handle is
        // nobody else's, and opening what isn't a texture's fails too.
        let desc = unsafe {
            DuplicateHandle(
                HANDLE(process.as_raw_handle()),
                HANDLE(number as usize as *mut c_void),
                GetCurrentProcess(),
                &mut handle,
                0,
                false,
                DUPLICATE_SAME_ACCESS | DUPLICATE_CLOSE_SOURCE,
            )
            .map_err(|e| format!("taking a shared texture's handle: {e}"))?;
            let _close = OwnedHandle::from_raw_handle(handle.0);
            self.0
                .OpenSharedHandle(handle, &mut resource)
                .map_err(|e| format!("opening a shared texture: {e}"))?;
            resource.as_ref().map(|r| r.GetDesc())
        };
        let (Some(resource), Some(desc)) = (resource, desc) else {
            return Err("a shared texture's handle opened nothing".into());
        };
        let expected = desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
            && desc.Format == DXGI_FORMAT_R8G8B8A8_UNORM
            && (desc.Width, desc.Height) == (width.into(), height);
        if !expected {
            let (w, h, format) = (desc.Width, desc.Height, desc.Format.0);
            return Err(format!("a shared texture of {width}x{height} is {w}x{h}, format {format}"));
        }
        Ok(SharedTexture { resource, width, height })
    }
}

// gtk4-rs has these only in a crate of their own (gdk4-win32), for one builder.
// They're why the editor needs GTK 4.20 on Windows (docs/dev-setup.md), where we
// build and ship GTK ourselves.
#[link(name = "gtk-4")]
unsafe extern "C" {
    fn gdk_d3d12_texture_builder_new() -> *mut glib::gobject_ffi::GObject;
    fn gdk_d3d12_texture_builder_set_resource(
        builder: *mut glib::gobject_ffi::GObject,
        resource: *mut c_void,
    );
    fn gdk_d3d12_texture_builder_set_premultiplied(
        builder: *mut glib::gobject_ffi::GObject,
        premultiplied: glib::ffi::gboolean,
    );
    fn gdk_d3d12_texture_builder_build(
        builder: *mut glib::gobject_ffi::GObject,
        destroy: Option<unsafe extern "C" fn(*mut c_void)>,
        data: *mut c_void,
        error: *mut *mut glib::ffi::GError,
    ) -> *mut gdk::ffi::GdkTexture;
}

type Released = Box<dyn FnOnce() + Send>;

/// `data` is a `Box<Released>`, given up for this one call.
unsafe extern "C" fn release(data: *mut c_void) {
    // SAFETY: as above.
    let released = unsafe { Box::from_raw(data.cast::<Released>()) };
    // Nothing may unwind into GTK.
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(*released));
}

/// The texture for GTK, which calls `released` when it's done with it, maybe on
/// another thread. Nothing may draw into it until then. If GTK refuses it,
/// `released` is dropped, not called.
pub fn show(
    texture: &SharedTexture,
    released: impl FnOnce() + Send + 'static,
) -> Result<gdk::Texture, String> {
    let released: Box<Released> = Box::new(Box::new(released));
    let released = Box::into_raw(released);
    // SAFETY: the builder keeps its own reference to the resource, and the
    // texture takes that over. GTK calls `release` once, if it makes a texture,
    // and never if not, when the box is ours again.
    unsafe {
        let builder = gdk_d3d12_texture_builder_new();
        gdk_d3d12_texture_builder_set_resource(builder, texture.resource.as_raw());
        gdk_d3d12_texture_builder_set_premultiplied(builder, glib::ffi::GTRUE); // opaque, so either
        let mut error = std::ptr::null_mut();
        let made = gdk_d3d12_texture_builder_build(builder, Some(release), released.cast(), &mut error);
        glib::gobject_ffi::g_object_unref(builder);
        if made.is_null() {
            drop(Box::from_raw(released));
            let why = if error.is_null() {
                "for no reason given".into()
            } else {
                glib::translate::from_glib_full::<_, glib::Error>(error).to_string()
            };
            return Err(format!("GTK can't show a shared texture: {why}"));
        }
        Ok(glib::translate::from_glib_full(made))
    }
}
