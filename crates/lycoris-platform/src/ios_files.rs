//! Files on iOS: the system document picker, and backup exclusion.
//!
//! The picker asks for a copy (`asCopy`), so iOS copies the chosen file
//! (from Files, iCloud Drive, a USB drive or a server added in Files) into
//! this app's temporary inbox, and no security-scoped access is held. The
//! caller moves it where it belongs.
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained,
    runtime::ProtocolObject,
};
use objc2_foundation::{NSArray, NSNumber, NSObject, NSObjectProtocol, NSString, NSURL};
use objc2_ui_kit::{
    UIApplication, UIDocumentPickerDelegate, UIDocumentPickerViewController, UIViewController,
    UIWindowScene,
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};

/// The picker's answer once the user has chosen: the copied file, or `None`
/// on cancel.
type Answer = Arc<Mutex<Option<Option<PathBuf>>>>;

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and the class
    // neither implements Drop nor declares other ivars.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "LycorisDocumentPickerDelegate"]
    #[ivars = Answer]
    struct PickerDelegate;

    unsafe impl NSObjectProtocol for PickerDelegate {}

    unsafe impl UIDocumentPickerDelegate for PickerDelegate {
        #[unsafe(method(documentPicker:didPickDocumentsAtURLs:))]
        fn did_pick(&self, _controller: &UIDocumentPickerViewController, urls: &NSArray<NSURL>) {
            let path = urls
                .firstObject()
                .and_then(|url| url.path())
                .map(|path| PathBuf::from(path.to_string()));
            *self.ivars().lock().unwrap_or_else(PoisonError::into_inner) = Some(path);
        }

        #[unsafe(method(documentPickerWasCancelled:))]
        fn cancelled(&self, _controller: &UIDocumentPickerViewController) {
            *self.ivars().lock().unwrap_or_else(PoisonError::into_inner) = Some(None);
        }
    }
);

/// A presented document picker. Poll it from the main thread.
pub struct DocumentPicker {
    answer: Answer,
    // UIKit holds its delegate weakly.
    _delegate: Retained<PickerDelegate>,
    _controller: Retained<UIDocumentPickerViewController>,
}

impl DocumentPicker {
    /// Present a picker for one file of any type over the app's window.
    /// Main thread only.
    pub fn present() -> Result<Self, String> {
        let mtm = MainThreadMarker::new().ok_or("the document picker needs the main thread")?;
        let presenter = top_view_controller(mtm).ok_or("the app has no window to present over")?;
        let answer: Answer = Arc::new(Mutex::new(None));
        let delegate = PickerDelegate::alloc(mtm).set_ivars(Arc::clone(&answer));
        // SAFETY: NSObject's designated initializer on a freshly allocated
        // instance whose ivars are set.
        let delegate: Retained<PickerDelegate> = unsafe { msg_send![super(delegate), init] };
        // Any file: a `.iso` without a registered type, or a renamed one,
        // must still be choosable; the game validates what it opens.
        // SAFETY: a framework type constant.
        let types = NSArray::from_slice(&[unsafe { objc2_uniform_type_identifiers::UTTypeData }]);
        let controller = UIDocumentPickerViewController::initForOpeningContentTypes_asCopy(
            UIDocumentPickerViewController::alloc(mtm),
            &types,
            true,
        );
        controller.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        presenter.presentViewController_animated_completion(&controller, true, None);
        Ok(Self {
            answer,
            _delegate: delegate,
            _controller: controller,
        })
    }

    /// `None` while the picker is open; then the copied file, or `None` on
    /// cancel.
    pub fn poll(&self) -> Option<Option<PathBuf>> {
        self.answer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }
}

/// The view controller on top of the app's key window.
fn top_view_controller(mtm: MainThreadMarker) -> Option<Retained<UIViewController>> {
    let application = UIApplication::sharedApplication(mtm);
    let scenes = application.connectedScenes();
    let window = scenes
        .iter()
        .find_map(|scene| {
            let scene = scene.downcast::<UIWindowScene>().ok()?;
            scene.keyWindow().or_else(|| scene.windows().firstObject())
        })
        .or_else(|| {
            // An app without a scene manifest (winit's) may list its window
            // only on the application.
            #[allow(deprecated)]
            application
                .keyWindow()
                .or_else(|| application.windows().firstObject())
        })?;
    let mut top = window.rootViewController()?;
    while let Some(presented) = top.presentedViewController() {
        top = presented;
    }
    Some(top)
}

/// Keep `path` out of iCloud and device backups: a game copied into the app
/// is large and can be added again.
pub fn exclude_from_backup(path: &Path) -> Result<(), String> {
    let path = NSString::from_str(&path.to_string_lossy());
    let url = NSURL::fileURLWithPath(&path);
    let yes = NSNumber::new_bool(true);
    // SAFETY: a file URL, a boolean and Foundation's own resource key.
    unsafe {
        url.setResourceValue_forKey_error(
            Some(&yes),
            objc2_foundation::NSURLIsExcludedFromBackupKey,
        )
    }
    .map_err(|error| error.localizedDescription().to_string())
}
