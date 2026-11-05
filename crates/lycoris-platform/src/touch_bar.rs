//! The macOS Touch Bar: up to four party portraits, each opening a popover
//! with that member's pictures (AppKit adds the popover's close button), then
//! the status pictures. The game draws every picture; this module only shows
//! them.
//!
//! The bar is built once on the game window and then updated in place: a
//! picture change swaps an image, and only a different party changes the
//! item list, so an open popover stays open while its numbers change.
use objc2::{
    AnyThread, MainThreadMarker, MainThreadOnly, Message, rc::Retained, runtime::AnyObject, sel,
};
use objc2_app_kit::{
    NSBitmapImageRep, NSButton, NSCustomTouchBarItem, NSDeviceRGBColorSpace, NSImage,
    NSImageScaling, NSImageView, NSPopoverTouchBarItem, NSTouchBar, NSTouchBarItem,
    NSTouchBarItemIdentifier, NSTouchBarItemIdentifierFixedSpaceLarge, NSTouchBarItemPriorityLow,
    NSTouchBarItemPriorityNormal, NSView,
};
use objc2_foundation::{NSArray, NSSet, NSSize, NSString};
use std::{cell::RefCell, ffi::c_void, ptr::NonNull};

/// The game's party slots on the bar.
pub const MEMBERS: usize = 4;
/// Status pictures after the portraits.
pub const STATUS: usize = 3;
/// Pictures in one member's popover.
pub const DETAILS: usize = 8;

/// An opaque RGBA picture, top row first, at the Touch Bar's 2x density.
#[derive(Debug, Clone, Copy)]
pub struct Picture<'a> {
    pub width: u32,
    pub height: u32,
    pub rgba: &'a [u8],
}

/// One popover picture; AppKit leaves `optional` ones out first when the
/// bar has no room for all of them.
#[derive(Debug, Clone, Copy)]
pub struct Detail<'a> {
    pub picture: Picture<'a>,
    pub optional: bool,
}

/// One party member: the portrait button and the popover's pictures.
#[derive(Debug, Clone)]
pub struct Member<'a> {
    pub portrait: Picture<'a>,
    pub details: Vec<Detail<'a>>,
}

struct Slot {
    button: Retained<NSButton>,
    popover: Retained<NSTouchBar>,
    details: Vec<(Retained<NSCustomTouchBarItem>, Retained<NSImageView>)>,
    shown_details: usize,
}

struct Bar {
    bar: Retained<NSTouchBar>,
    slots: Vec<Slot>,
    status: Vec<Retained<NSImageView>>,
    /// Item identifiers the bar shows now; set again only when they change.
    shown: Vec<String>,
}

thread_local! {
    static BAR: RefCell<Option<Bar>> = const { RefCell::new(None) };
}

fn identifier(name: &str) -> Retained<NSTouchBarItemIdentifier> {
    NSString::from_str(&format!("com.lycoristales.touchbar.{name}"))
}

/// An `NSImage` of `picture`, sized in points (half its pixels).
fn image(picture: Picture<'_>) -> Option<Retained<NSImage>> {
    let (width, height) = (picture.width as usize, picture.height as usize);
    if width == 0 || height == 0 || picture.rgba.len() != width * height * 4 {
        return None;
    }
    // SAFETY: null planes make the rep allocate its own buffer of
    // `width * 4 * height` bytes (8-bit RGBA, unplanar, no padding), and
    // `NSDeviceRGBColorSpace` is AppKit's own constant.
    let rep = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            width as isize,
            height as isize,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            (width * 4) as isize,
            32,
        )
    }?;
    let data = rep.bitmapData();
    if data.is_null() {
        return None;
    }
    // SAFETY: the rep owns `width * 4 * height` bytes at `data` (above), and
    // the source slice was checked to be exactly that long.
    unsafe { std::ptr::copy_nonoverlapping(picture.rgba.as_ptr(), data, picture.rgba.len()) };
    let size = NSSize::new(width as f64 / 2.0, height as f64 / 2.0);
    rep.setSize(size);
    let image = NSImage::initWithSize(NSImage::alloc(), size);
    image.addRepresentation(&rep);
    Some(image)
}

fn image_view(mtm: MainThreadMarker) -> Retained<NSImageView> {
    let view = NSImageView::new(mtm);
    view.setImageScaling(NSImageScaling::ScaleNone);
    view
}

fn custom_item(name: &str, view: &NSView, mtm: MainThreadMarker) -> Retained<NSCustomTouchBarItem> {
    let item = NSCustomTouchBarItem::initWithIdentifier(
        NSCustomTouchBarItem::alloc(mtm),
        &identifier(name),
    );
    item.setView(view);
    item
}

fn set_identifiers(bar: &NSTouchBar, names: &[String]) {
    let identifiers: Vec<Retained<NSTouchBarItemIdentifier>> = names
        .iter()
        .map(|name| match name.as_str() {
            // SAFETY: AppKit's own constant, read on the main thread.
            "space" => unsafe { NSTouchBarItemIdentifierFixedSpaceLarge }.retain(),
            name => identifier(name),
        })
        .collect();
    bar.setDefaultItemIdentifiers(&NSArray::from_retained_slice(&identifiers));
}

fn build(mtm: MainThreadMarker) -> Bar {
    let bar = NSTouchBar::new(mtm);
    let mut templates: Vec<Retained<NSTouchBarItem>> = Vec::new();
    let mut slots = Vec::new();
    for slot in 0..MEMBERS {
        let item = NSPopoverTouchBarItem::initWithIdentifier(
            NSPopoverTouchBarItem::alloc(mtm),
            &identifier(&format!("party.{slot}")),
        );
        let popover = NSTouchBar::new(mtm);
        let mut details = Vec::new();
        for index in 0..DETAILS {
            let view = image_view(mtm);
            details.push((
                custom_item(&format!("party.{slot}.{index}"), &view, mtm),
                view,
            ));
        }
        let detail_items: Vec<Retained<NSTouchBarItem>> = details
            .iter()
            .map(|(item, _)| Retained::into_super(item.clone()))
            .collect();
        popover.setTemplateItems(&NSSet::from_retained_slice(&detail_items));
        item.setPopoverTouchBar(&popover);
        item.setShowsCloseButton(true);
        // A borderless picture button that opens the popover, in place of
        // AppKit's bezeled one. The bar's template set keeps `item` alive
        // for the button's unretained target.
        let placeholder = NSImage::initWithSize(NSImage::alloc(), NSSize::new(1.0, 1.0));
        let target: &AnyObject = &item;
        // SAFETY: `target` is a live NSPopoverTouchBarItem, whose
        // `showPopover:` takes the sender as its one argument.
        let button = unsafe {
            NSButton::buttonWithImage_target_action(
                &placeholder,
                Some(target),
                Some(sel!(showPopover:)),
                mtm,
            )
        };
        button.setBordered(false);
        button.setImageScaling(NSImageScaling::ScaleNone);
        item.setCollapsedRepresentation(&button);
        templates.push(Retained::into_super(item));
        slots.push(Slot {
            button,
            popover,
            details,
            shown_details: 0,
        });
    }
    let mut status = Vec::new();
    for index in 0..STATUS {
        let view = image_view(mtm);
        templates.push(Retained::into_super(custom_item(
            &format!("status.{index}"),
            &view,
            mtm,
        )));
        status.push(view);
    }
    bar.setTemplateItems(&NSSet::from_retained_slice(&templates));
    Bar {
        bar,
        slots,
        status,
        shown: Vec::new(),
    }
}

/// Give the window holding `ns_view` (raw-window-handle's AppKit view) the
/// game's Touch Bar, empty until [`show`]. Main thread only.
pub fn install(ns_view: NonNull<c_void>) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    // SAFETY: raw-window-handle's AppKit handle is a live NSView of this app,
    // read on the main thread.
    let view: &NSView = unsafe { ns_view.cast::<NSView>().as_ref() };
    let Some(window) = view.window() else {
        eprintln!("touch bar: the game's view has no window");
        return;
    };
    BAR.with(|held| {
        let mut held = held.borrow_mut();
        let bar = held.get_or_insert_with(|| build(mtm));
        window.setTouchBar(Some(&bar.bar));
    });
}

/// Show these members (empty slots are left out) and status pictures.
pub fn show(members: &[Option<Member<'_>>; MEMBERS], status: &[Picture<'_>]) {
    BAR.with(|held| {
        let mut held = held.borrow_mut();
        let Some(bar) = held.as_mut() else {
            return;
        };
        let mut names = Vec::new();
        for (index, (slot, member)) in bar.slots.iter_mut().zip(members).enumerate() {
            let Some(member) = member else {
                continue;
            };
            names.push(format!("party.{index}"));
            slot.button.setImage(image(member.portrait).as_deref());
            for ((item, view), detail) in slot.details.iter().zip(&member.details) {
                view.setImage(image(detail.picture).as_deref());
                item.setVisibilityPriority(if detail.optional {
                    NSTouchBarItemPriorityLow
                } else {
                    NSTouchBarItemPriorityNormal
                });
            }
            let count = member.details.len().min(DETAILS);
            if count != slot.shown_details {
                slot.shown_details = count;
                let details: Vec<String> = (0..count)
                    .map(|detail| format!("party.{index}.{detail}"))
                    .collect();
                set_identifiers(&slot.popover, &details);
            }
        }
        if !names.is_empty() {
            names.push("space".to_owned());
        }
        for (index, (view, picture)) in bar.status.iter().zip(status).enumerate() {
            view.setImage(image(*picture).as_deref());
            names.push(format!("status.{index}"));
        }
        if names != bar.shown {
            set_identifiers(&bar.bar, &names);
            bar.shown = names;
        }
    });
}

/// Empty the bar (no game running); AppKit's own controls remain.
pub fn clear() {
    BAR.with(|held| {
        if let Some(bar) = held.borrow_mut().as_mut()
            && !bar.shown.is_empty()
        {
            set_identifiers(&bar.bar, &[]);
            bar.shown.clear();
        }
    });
}
