//! The iOS scene life cycle. iOS 27 stops an app that has not adopted scenes
//! at launch (`UIApplicationEvaluateRuntimeIssueForNoSceneLifecycleAdoption`).
//! winit 0.30 starts UIKit without scenes and creates its window with none,
//! so Info.plist names this delegate as the app's one window scene's, and the
//! game hands winit's window over with [`adopt_window`] to be placed in it.
//! UIKit still posts the application-wide notifications winit listens to.
use objc2::{ClassType, MainThreadMarker, MainThreadOnly, Message, define_class, rc::Retained};
use objc2_foundation::{NSObject, NSObjectProtocol};
use objc2_ui_kit::{
    UIScene, UISceneConnectionOptions, UISceneDelegate, UISceneSession, UIView, UIWindow,
    UIWindowScene, UIWindowSceneDelegate,
};
use std::{cell::RefCell, ffi::c_void, ptr::NonNull};

thread_local! {
    /// The connected window scene (main thread).
    static SCENE: RefCell<Option<Retained<UIWindowScene>>> = const { RefCell::new(None) };
    /// Windows created before the scene connected.
    static WAITING: RefCell<Vec<Retained<UIWindow>>> = const { RefCell::new(Vec::new()) };
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and the class
    // neither implements Drop nor declares ivars.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "LycorisSceneDelegate"]
    struct SceneDelegate;

    unsafe impl NSObjectProtocol for SceneDelegate {}

    unsafe impl UISceneDelegate for SceneDelegate {
        #[unsafe(method(scene:willConnectToSession:options:))]
        fn will_connect(
            &self,
            scene: &UIScene,
            _session: &UISceneSession,
            _options: &UISceneConnectionOptions,
        ) {
            let Ok(scene) = scene.retain().downcast::<UIWindowScene>() else {
                return;
            };
            SCENE.with(|held| *held.borrow_mut() = Some(scene.clone()));
            for window in WAITING.with(|waiting| std::mem::take(&mut *waiting.borrow_mut())) {
                place(&window, &scene);
            }
        }
    }

    unsafe impl UIWindowSceneDelegate for SceneDelegate {}
);

/// Register the delegate class Info.plist names, before UIKit starts (before
/// winit's `run_app`).
pub fn register() {
    let _ = SceneDelegate::class();
}

/// Put the window holding `ui_view` (raw-window-handle's UIKit view) in the
/// app's scene, now or once it connects. Main thread only.
pub fn adopt_window(ui_view: NonNull<c_void>) {
    if MainThreadMarker::new().is_none() {
        return;
    }
    // SAFETY: raw-window-handle's UIKit handle is a live UIView of this app,
    // read on the main thread.
    let view: &UIView = unsafe { ui_view.cast::<UIView>().as_ref() };
    let Some(window) = view.window() else {
        eprintln!("ios: the game's view has no window to place in the scene");
        return;
    };
    match SCENE.with(|held| held.borrow().clone()) {
        Some(scene) => place(&window, &scene),
        None => WAITING.with(|waiting| waiting.borrow_mut().push(window)),
    }
}

fn place(window: &UIWindow, scene: &UIWindowScene) {
    window.setWindowScene(Some(scene));
    // A window made before its scene keeps the frame it was made with (the
    // screen as it stood then); give it the scene's whole screen, so the
    // game's view and its Metal layer resize to match.
    window.setFrame(scene.screen().bounds());
    window.makeKeyAndVisible();
}
