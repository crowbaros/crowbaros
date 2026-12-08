use crate::State;

impl State {
    /// Renders a capture scene into CPU pixels (for shared-memory capture
    /// buffers), using the GPU backend when available and falling back to the
    /// CPU renderer for non-GPU scenes.
    pub(crate) fn render_capture(
        &mut self,
        scene: &crate::model::scene::Scene,
    ) -> Result<crate::image::Image, &'static str> {
        if let Some(mut backend) = self.backend.take() {
            let gpu = backend.capture_scene_gpu(self, scene);
            self.backend = Some(backend);
            if let Some(image) = gpu {
                self.captures.drew_to_shm();
                self.captures.read_back_from_gpu();
                return Ok(image);
            }
        }
        if let Some(gles) = self.dmabufs.gpu_context() {
            let mut renderer = self
                .capture_renderer
                .take()
                .unwrap_or_else(|| crate::model::render::Renderer::new(gles));
            let rendered = renderer.draw_to_image(self, scene);
            self.capture_renderer = Some(renderer);
            if let Ok(image) = rendered {
                self.captures.drew_to_shm();
                self.captures.read_back_from_gpu();
                return Ok(image);
            }
        }
        if self.scene_has_gpu_content(scene) {
            return Err("GPU capture failed for a hardware-rendered surface");
        }
        self.captures.drew_to_shm();
        Ok(self.draw_scene(scene))
    }

    /// Draws a capture scene straight into an already-prepared GPU dma-buf
    /// render `target` inside `draw_damage`, with zero CPU pixel readback (ADR 0047).
    pub(crate) fn render_capture_to_dmabuf_target(
        &mut self,
        target: &fulcrum_sys::gles::Target,
        scene: &crate::model::scene::Scene,
        draw_damage: &[crate::geometry::Rect],
    ) -> Result<(), &'static str> {
        let mut drew = false;
        if let Some(mut backend) = self.backend.take() {
            drew = backend.render_scene_to_target(self, scene, target, draw_damage);
            self.backend = Some(backend);
        }
        if !drew && let Some(gles) = self.dmabufs.gpu_context() {
            let mut renderer = self
                .capture_renderer
                .take()
                .unwrap_or_else(|| crate::model::render::Renderer::new(gles));
            renderer.draw(self, scene, target, draw_damage);
            self.capture_renderer = Some(renderer);
            drew = true;
        }
        if !drew {
            return Err("no GPU renderer available for dma-buf capture");
        }
        self.captures.drew_to_dmabuf();
        Ok(())
    }
}
