//! WebAssembly (WebGPU) browser player entrypoint for published `.bs2m` movies.
//!
//! Built for `wasm32-unknown-unknown` with `scripts/build-web.sh player`.
//! Native builds compile this crate as an empty stub so desktop workspace
//! builds stay fast and free of web-only glue.

#![forbid(unsafe_code)]

#[cfg(target_arch = "wasm32")]
mod web {
    use backstage_player::{WebOptions, run_movie_bytes};
    use wasm_bindgen::prelude::*;

    /// Decodes a published `.bs2m` movie from `bytes` and starts the WebGPU
    /// player on `canvas` (or `#backstage-stage` / a new canvas when `None`).
    ///
    /// If `on_error` is provided, it is called with a message string if async
    /// WebGPU setup or the surface fails.
    #[wasm_bindgen]
    pub fn play_movie(
        bytes: &[u8],
        canvas: Option<web_sys::HtmlCanvasElement>,
        on_error: Option<js_sys::Function>,
    ) -> Result<(), JsValue> {
        let on_error = on_error.map(|cb| {
            Box::new(move |msg: String| {
                let _ = cb.call1(&JsValue::NULL, &JsValue::from_str(&msg));
            }) as Box<dyn FnOnce(String)>
        });
        run_movie_bytes(bytes, WebOptions { canvas, title: None, on_error })
            .map_err(|e| JsValue::from_str(&format!("{e:#}")))
    }
}
