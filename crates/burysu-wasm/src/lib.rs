//! Browser entry point: create the WebGPU surface from a canvas, hand it to
//! the renderer, and drive the requestAnimationFrame loop.

// This crate is web-only; it compiles to nothing on native targets so that
// plain `cargo test` over the workspace works.
#![cfg(target_arch = "wasm32")]

use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

/// Shared handle to the rAF callback, so the closure can reschedule itself.
type FrameCallback = Rc<RefCell<Option<Closure<dyn FnMut()>>>>;

#[wasm_bindgen(start)]
fn init() {
    console_error_panic_hook::set_once();
}

/// Start rendering into the canvas with the given element id.
/// Resolves once the render loop is running; rejects with a message suitable
/// for showing on the capability page (FR-APP-2).
#[wasm_bindgen]
pub async fn run(canvas_id: String) -> Result<(), JsValue> {
    let window = web_sys::window().ok_or("no window")?;
    let document = window.document().ok_or("no document")?;
    let canvas: web_sys::HtmlCanvasElement = document
        .get_element_by_id(&canvas_id)
        .ok_or_else(|| JsValue::from_str(&format!("no canvas #{canvas_id}")))?
        .dyn_into()
        .map_err(|_| "element is not a canvas")?;
    let (width, height) = (canvas.width(), canvas.height());
    let fps_el = document.get_element_by_id("fps");

    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let surface = instance
        .create_surface(wgpu::SurfaceTarget::Canvas(canvas))
        .map_err(|e| format!("create_surface failed: {e}"))?;

    let mut renderer = burysu_gpu::Renderer::new(&instance, surface, width, height)
        .await
        .map_err(|e| JsValue::from_str(&e))?;

    // requestAnimationFrame loop (the standard Rc<RefCell<Closure>> dance).
    let cb: FrameCallback = Rc::new(RefCell::new(None));
    let cb_starter = cb.clone();
    let t0 = js_sys::Date::now();
    let mut frames = 0u32;
    let mut window_start = t0;
    let mut first_frame = true;

    *cb_starter.borrow_mut() = Some(Closure::new(move || {
        let now = js_sys::Date::now();
        let t = ((now - t0) / 1000.0) as f32;
        if let Err(e) = renderer.render(t) {
            web_sys::console::error_1(&format!("render error: {e}").into());
            return; // don't reschedule — stop the loop on surface loss for M0
        }
        if first_frame {
            first_frame = false;
            web_sys::console::log_1(&"burysu: first frame presented".into());
        }

        // FPS readout for the Pi 5 spike (bench/PI5-SPIKE.md).
        frames += 1;
        if frames == 60 {
            let ms = (now - window_start) / 60.0;
            if let Some(el) = &fps_el {
                el.set_text_content(Some(&format!("{:.0} fps ({ms:.1} ms/frame)", 1000.0 / ms)));
            }
            frames = 0;
            window_start = now;
        }

        request_frame(&cb);
    }));

    request_frame(&cb_starter);
    Ok(())
}

fn request_frame(cb: &FrameCallback) {
    if let Some(closure) = cb.borrow().as_ref() {
        web_sys::window()
            .unwrap()
            .request_animation_frame(closure.as_ref().unchecked_ref())
            .expect("requestAnimationFrame failed");
    }
}
