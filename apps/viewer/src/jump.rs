// SPDX-License-Identifier: MIT
use super::*;
use crate::{
    app::{Document, Raster},
    pdf_layout::{PageTextLayout, PdfRect},
};
use crowbar_actions::{
    ActionError,
    viewer::{Highlight, JumpLocation, JumpRequest, JumpServer},
};
use std::time::Duration;

type Rect = (f32, f32, f32, f32);

#[derive(Clone)]
pub(crate) struct Citation {
    pub(crate) page: usize,
    pub(crate) rects: Arc<[Rect]>,
    pub(crate) label: String,
}

pub(crate) fn start(cx: &mut Context<Viewer>) {
    register(cx, |sender| {
        JumpServer::from_env(move |request| {
            let _ = sender.try_send(request);
        })
    });
}

fn register(
    cx: &mut Context<Viewer>,
    open: impl Fn(async_channel::Sender<JumpRequest>) -> Result<Option<JumpServer>, ActionError> + Clone + Send + 'static,
) {
    let task = cx.spawn(async move |this, cx| {
        let (tx, rx) = async_channel::bounded(1);
        let mut delay = Duration::from_millis(25);
        loop {
            let sender = tx.clone();
            let open = open.clone();
            let opened = cx.background_executor().spawn(async move { open(sender) }).await;
            match opened {
                Ok(Some(server)) => {
                    let _ = this.update(cx, |_, cx| listen(server, rx, cx));
                    return;
                }
                Err(error) => {
                    eprintln!("Viewer jumps unavailable: {error}");
                    return;
                }
                Ok(None) => {
                    cx.background_executor().timer(delay).await;
                    delay = (delay * 2).min(Duration::from_secs(2));
                }
            }
        }
    });
    cx.on_release(move |_, _| drop(task)).detach();
}

fn listen(server: JumpServer, requests: async_channel::Receiver<JumpRequest>, cx: &mut Context<Viewer>) {
    let task = cx.spawn(async move |this, cx| {
        while let Ok(request) = requests.recv().await {
            if this.update(cx, |view, cx| receive(view, request, cx)).is_err() {
                break;
            }
        }
    });
    cx.on_release(move |_, _| drop((server, task))).detach();
}

struct Page {
    index: usize,
    size: (f32, f32),
    layout: Option<Arc<PageTextLayout>>,
    citation: Option<Citation>,
    raster: Option<(u32, Raster)>,
}

impl Page {
    fn read(
        doc: &PdfDocument,
        index: usize,
        highlight: Option<&Highlight>,
        mut layout: Option<Arc<PageTextLayout>>,
        render: Option<(f32, f32)>,
    ) -> Result<Self, ActionError> {
        let size = doc.page_size(index).map_err(ActionError::unavailable)?;
        let citation = match highlight {
            None => None,
            Some(Highlight::Rectangle([x, y, w, h])) => {
                let rect = PdfRect::new(*x, *y, x + w, y + h)
                    .filter(|r| r.x_max <= size.0 && r.y_max <= size.1)
                    .and_then(|r| r.normalized(size.0, size.1))
                    .ok_or_else(|| ActionError::invalid_input("Choose a rectangle within the PDF page."))?;
                Some(Citation {
                    page: index,
                    rects: Arc::from([rect]),
                    label: format!(
                        "Page {} · Highlighted area at {x}, {y}, width {w}, height {h} points",
                        index + 1
                    ),
                })
            }
            Some(Highlight::Query(query)) => {
                let words = match &layout {
                    Some(words) => words,
                    None => layout.insert(Arc::new(doc.page_text_layout(index).map_err(ActionError::unavailable)?)),
                };
                let rects: Vec<_> = words
                    .search_highlights(query)
                    .into_iter()
                    .flat_map(|hit| hit.rects)
                    .filter_map(|r| r.normalized(words.width, words.height))
                    .collect();
                if rects.is_empty() {
                    return Err(ActionError::invalid_input("No matching text on that PDF page."));
                }
                Some(Citation {
                    page: index,
                    rects: rects.into(),
                    label: format!("Page {} · Highlighted “{query}”", index + 1),
                })
            }
        };
        let raster = if let Some((width, scale)) = render {
            let rendered = doc
                .render_page_viewport(index, width, scale)
                .map_err(ActionError::unavailable)?;
            let raster = Raster::new(rendered.width, rendered.height, rendered.rgba)
                .ok_or_else(|| ActionError::unavailable("Invalid PDF page dimensions."))?;
            Some((pdf_document::base_render_width(width, scale), raster))
        } else {
            None
        };
        Ok(Self {
            raster,
            index,
            size,
            layout,
            citation,
        })
    }
}

fn ready(view: &Viewer) -> Result<(), ActionError> {
    if !view.can_change_file() || view.grid.visible || view.fill.active {
        return Err(ActionError::conflict(
            "Finish the current Viewer operation before jumping.",
        ));
    }
    Ok(())
}

fn receive(view: &mut Viewer, mut request: JumpRequest, cx: &mut Context<Viewer>) {
    if let Err(error) = request.check_deadline().and_then(|()| ready(view)) {
        request.finish(Err(error));
        return;
    }
    match (&mut view.document, &mut request.location) {
        (Some(Document::Media(media)), JumpLocation::Time(time)) => {
            media.jump(*time, request);
        }
        (Some(Document::Pdf(doc)), JumpLocation::Page { index, highlight }) => {
            let index = *index;
            if index >= doc.page_count() {
                request.finish(Err(ActionError::invalid_input("That page is outside the open PDF.")));
                return;
            }
            if let Some(error) = view.page_failures.get(&index) {
                request.finish(Err(ActionError::unavailable(error.clone())));
                return;
            }
            let highlight = highlight.take();
            let doc = doc.clone();
            let layout = view.page_layouts.get(&index).cloned();
            let render = (!view.pages.contains_key(&index)).then(|| (view.pdf_layout().0, view.window_scale_factor));
            let generation = view.generation;
            let task = cx.background_executor().spawn(async move {
                let page = Page::read(&doc, index, highlight.as_ref(), layout, render)
                    .and_then(|page| request.check_workspace().map(|()| page));
                (page, request)
            });
            cx.spawn(async move |this, cx| {
                let (page, request) = task.await;
                let _ = this.update(cx, |view, cx| {
                    let result = page.and_then(|page| {
                        request.check_deadline()?;
                        ready(view)?;
                        if generation != view.generation {
                            return Err(ActionError::conflict("Viewer has opened another file."));
                        }
                        show_page(view, page, cx);
                        Ok(())
                    });
                    request.finish(result);
                });
            })
            .detach();
        }
        _ => request.finish(Err(ActionError::invalid_input(
            "Choose a PDF for a page or media for a time.",
        ))),
    }
}

fn show_page(view: &mut Viewer, page: Page, cx: &mut Context<Viewer>) {
    if let Some((width, raster)) = page.raster {
        view.pages.entry(page.index).or_insert(raster);
        view.page_render_widths.entry(page.index).or_insert(width);
    }
    view.page_sizes.insert(page.index, page.size);
    if let Some(layout) = page.layout {
        view.page_layouts.insert(page.index, layout);
    }
    view.text_focus_pending = false;
    view.page_selection = None;
    view.status.clear();
    view.select_page(page.index, cx);
    if let Some(citation) = page.citation {
        view.reveal_pdf_rect(page.index, citation.rects[0], cx);
        view.citation = Some(citation);
    }
}

#[cfg(test)]
pub(crate) mod tests;
