// Wisp taskbar add-on (wisp_tap.dll).
//
// Wisp loads this into explorer.exe with InitializeXamlDiagnosticsEx, the
// public XAML Diagnostics API. It watches the Windows 11 taskbar's XAML tree
// and restyles the real taskbar in place, macOS-dock style:
//   - background, top line and widgets button hidden,
//   - the buttons sit in a floating glass (acrylic) pill with bigger icons,
//     dots under running apps and the search box shrunk to an icon,
//   - icons grow as the mouse moves over them and bounce when an app opens,
//   - the tray and clock slide in as their own pill when the mouse reaches
//     the bottom-right corner.
// The look comes from a theme string Wisp sends ("glass=1;tint=1c1c1e;...").
// Everything it changes is a local value or an element it added, so turning
// it off (Wisp quits, or the switch in Settings) clears exactly those and the
// taskbar is back to normal without restarting Explorer.
//
// Wisp talks to it through a message-only window, class "WispTapWindow":
//   WM_TAP_SET      wParam bit 0 = dock style, bit 1 = icon zoom (0 = all off)
//   WM_COPYDATA     dwData 'WTHM': a new theme string (UTF-16)
//   WM_TAP_DUMP     writes the taskbar's XAML tree to %TEMP%\wisp-taskbar-tree.txt
//   WM_TAP_VERSION  returns the build id Wisp passed when loading this copy
// A newer copy loaded into the same Explorer (Wisp was updated) tells the
// older one to clear its changes and stop (WM_TAP_RETIRE), so only one acts.
// Nothing runs between taskbar changes; zoom and the tray only react to
// pointer events, and the tray's hide timer runs only while it's waiting.

#include <unknwn.h>
#include <windows.h>
#include <ocidl.h>
#include <xamlOM.h>
#undef GetCurrentTime // clashes with a WinRT method name

#include <winrt/base.h>
#include <winrt/Windows.Foundation.h>
#include <winrt/Windows.Foundation.Collections.h>
#include <winrt/Windows.Foundation.Numerics.h>
#include <winrt/Windows.UI.h>
#include <winrt/Windows.UI.Composition.h>
#include <winrt/Windows.UI.Input.h>
#include <winrt/Windows.UI.ViewManagement.h>
#include <winrt/Windows.UI.Xaml.h>
#include <winrt/Windows.UI.Xaml.Controls.h>
#include <winrt/Windows.UI.Xaml.Hosting.h>
#include <winrt/Windows.UI.Xaml.Input.h>
#include <winrt/Windows.UI.Xaml.Media.h>
#include <winrt/Windows.UI.Xaml.Shapes.h>

#include <cmath>
#include <cstdio>
#include <string>
#include <thread>
#include <vector>

#pragma comment(lib, "windowsapp.lib")
#pragma comment(lib, "user32.lib")
#pragma comment(lib, "ole32.lib")
#pragma comment(lib, "oleaut32.lib")
#pragma comment(linker, "/EXPORT:DllGetClassObject,PRIVATE")
#pragma comment(linker, "/EXPORT:DllCanUnloadNow,PRIVATE")

using namespace winrt;
using namespace winrt::Windows::Foundation;
using namespace winrt::Windows::UI::Xaml;
using namespace winrt::Windows::UI::Xaml::Controls;
using namespace winrt::Windows::UI::Xaml::Media;
namespace Shapes = winrt::Windows::UI::Xaml::Shapes;
namespace Comp = winrt::Windows::UI::Composition;
using winrt::Windows::Foundation::Numerics::float3;
using winrt::Windows::UI::Color;
using winrt::Windows::UI::ColorHelper;
using Obj = winrt::Windows::Foundation::IInspectable;

// {6E2A4C7B-1D3E-4B6F-8A9E-47B90E1F5C2D}; Wisp passes the same id.
static const CLSID CLSID_WispTap = {0x6e2a4c7b, 0x1d3e, 0x4b6f, {0x8a, 0x9e, 0x47, 0xb9, 0x0e, 0x1f, 0x5c, 0x2d}};

constexpr UINT WM_TAP_SET = WM_APP + 1;
constexpr UINT WM_TAP_DUMP = WM_APP + 2;
constexpr UINT WM_TAP_REFRESH = WM_APP + 3;
constexpr UINT WM_TAP_RETIRE = WM_APP + 4;
constexpr UINT WM_TAP_VERSION = WM_APP + 5;
constexpr UINT WM_TAP_BOUNCE = WM_APP + 6;
constexpr ULONG_PTR COPY_THEME = 0x5754484D; // 'WTHM'
constexpr wchar_t WINDOW_CLASS[] = L"WispTapWindow";
constexpr unsigned STYLE = 1, ZOOM = 2;

// Layout inside the 48 px taskbar (outer radius = inner + inset + border).
constexpr double DOCK_MARGIN = 2;      // gap above and below the pill
constexpr double DOCK_PAD = 6;         // pill padding left/right of the first/last button
constexpr double HOVER_RADIUS = 12;    // the buttons' own hover highlight
constexpr double DOT = 5;              // running-app dot
constexpr double TRAY_ZONE = 56;       // bottom-right corner that brings the tray in
constexpr int TRAY_HIDE_MS = 700;
// Zoom: the hovered icon grows up to 1 + ZOOM_MAX (less if it would leave the
// taskbar), neighbours less, within ZOOM_REACH px of the pointer.
constexpr float ZOOM_MAX = 0.45f;
constexpr double ZOOM_REACH = 120;
constexpr int ZOOM_MS = 140;
constexpr ULONGLONG BOUNCE_AFTER_MS = 4000; // no bounces for apps already open when the add-on loads

// ---------- theme ----------

struct Theme {
    bool glass = true;          // acrylic (blurs what's behind) or a plain colour
    uint32_t tint = 0x1C1C1E;   // RGB
    double alpha = 0.45;        // tint strength 0..1
    double radius = 15;         // pill corners
    double icon = 28;           // icon size, px (Windows uses 24)
    bool dots = true;           // dots under running apps
    bool search = true;         // search box -> search icon
    bool tray = true;           // tray + clock on hover (else hidden)
    bool bounce = true;         // bounce when an app opens
};

static Theme parse_theme(std::wstring_view s) {
    Theme t;
    while (!s.empty()) {
        auto end = s.find(L';');
        auto item = s.substr(0, end);
        s = end == std::wstring_view::npos ? std::wstring_view{} : s.substr(end + 1);
        auto eq = item.find(L'=');
        if (eq == std::wstring_view::npos) continue;
        std::wstring key(item.substr(0, eq)), val(item.substr(eq + 1));
        double num = _wtof(val.c_str());
        bool on = val == L"1";
        if (key == L"glass") t.glass = on;
        else if (key == L"tint") t.tint = wcstoul(val.c_str(), nullptr, 16) & 0xFFFFFF;
        else if (key == L"alpha") t.alpha = (std::min)(1.0, (std::max)(0.0, num));
        else if (key == L"radius") t.radius = (std::min)(24.0, (std::max)(0.0, num));
        else if (key == L"icon") t.icon = (std::min)(34.0, (std::max)(20.0, num));
        else if (key == L"dots") t.dots = on;
        else if (key == L"search") t.search = on;
        else if (key == L"tray") t.tray = on;
        else if (key == L"bounce") t.bounce = on;
    }
    return t;
}

static Color rgb(uint32_t v, uint8_t a = 255) {
    return ColorHelper::FromArgb(a, uint8_t(v >> 16), uint8_t(v >> 8), uint8_t(v));
}

/// Light or dark glyphs for the theme's surface; Default when the tint is too
/// faint to decide (the wallpaper shows through).
static winrt::Windows::UI::Xaml::ElementTheme text_theme(Theme const& t) {
    if (t.glass && t.alpha < 0.25) return ElementTheme::Default;
    double r = ((t.tint >> 16) & 255) / 255.0, g = ((t.tint >> 8) & 255) / 255.0, b = (t.tint & 255) / 255.0;
    double lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    if (lum > 0.6) return ElementTheme::Light;
    if (lum < 0.35) return ElementTheme::Dark;
    return ElementTheme::Default;
}

// ---------- state (UI thread only, except the advise thread) ----------

struct Button {
    weak_ref<FrameworkElement> button;
    weak_ref<FrameworkElement> icon;
};

struct Dock {
    weak_ref<FrameworkElement> frame;      // Taskbar.TaskbarFrame
    weak_ref<FrameworkElement> repeater;   // TaskbarFrameRepeater: full-width row holding the buttons
    weak_ref<Panel> root;                  // its parent grid, holds our pill
    Border pill{nullptr};
    event_token layout{};
    // Added with handledEventsToo: the buttons mark pointer events handled.
    Obj onMove{nullptr}, onExit{nullptr}; // boxed PointerEventHandlers
};

struct Tray {
    weak_ref<FrameworkElement> frame;  // SystemTray.SystemTrayFrame
    weak_ref<Panel> host;              // XamlRoot content, holds our corner zone
    Border zone{nullptr};
    DispatcherTimer hideTimer{nullptr};
    event_token zoneEnter{}, tick{};
    bool shown = false;
};

extern "C" IMAGE_DOS_HEADER __ImageBase; // this DLL's module handle

static com_ptr<IXamlDiagnostics> g_diag;
static com_ptr<IVisualTreeService3> g_tree;
static com_ptr<IVisualTreeServiceCallback2> g_self;
static bool g_retired = false;
static unsigned long g_version = 0; // from Wisp's initialization data: "<flags> <build id> <theme>"
static Theme g_theme;
// Counters shown in the dump, to check the add-on stays idle.
static unsigned long long g_nLayout = 0, g_nPill = 0, g_nRefresh = 0, g_nTree = 0, g_nBounce = 0;
static HWND g_wnd = nullptr;
static unsigned g_flags = STYLE | ZOOM;
static bool g_refreshQueued = false;
static ULONGLONG g_loadedAt = 0;
static std::vector<weak_ref<FrameworkElement>> g_frames;
static std::vector<Dock> g_docks;
static std::vector<Tray> g_trays;
static std::vector<Button> g_buttons;
static std::vector<weak_ref<FrameworkElement>> g_bounces; // running indicators that just appeared
// Elements we changed a local value on, so turning off can clear exactly those.
static std::vector<std::pair<weak_ref<DependencyObject>, DependencyProperty>> g_touched;

static bool same(Obj const& a, Obj const& b) {
    return a && b && get_abi(a.as<IUnknown>()) == get_abi(b.as<IUnknown>());
}

template <typename T>
static T lock(weak_ref<T> const& w) {
    return w ? w.get() : nullptr;
}

static void set_local(DependencyObject const& o, DependencyProperty const& p, Obj const& v) {
    o.SetValue(p, v);
    for (auto& [w, prop] : g_touched) {
        if (prop == p && same(lock(w), o)) return;
    }
    g_touched.emplace_back(make_weak(o), p);
}

/// Windows' "Animation effects" setting (Settings > Accessibility > Visual effects).
static bool animations_on() {
    try {
        return winrt::Windows::UI::ViewManagement::UISettings().AnimationsEnabled();
    } catch (...) {
        return true;
    }
}

// ---------- error log (%TEMP%\wisp-tap.log, only written when something fails) ----------

static void log(wchar_t const* where, wchar_t const* what) {
    wchar_t path[MAX_PATH];
    GetTempPathW(MAX_PATH, path);
    wcscat_s(path, L"wisp-tap.log");
    FILE* f = nullptr;
    if (_wfopen_s(&f, path, L"a, ccs=UTF-8") || !f) return;
    SYSTEMTIME t;
    GetLocalTime(&t);
    fwprintf(f, L"%02d:%02d:%02d %s: %s\n", t.wHour, t.wMinute, t.wSecond, where, what);
    fclose(f);
}

#define GUARD(where)                              \
    catch (hresult_error const& e) {              \
        log(where, e.message().c_str());          \
    }                                             \
    catch (std::exception const& e) {             \
        log(where, to_hstring(e.what()).c_str()); \
    }                                             \
    catch (...) {                                 \
        log(where, L"unknown error");             \
    }

// ---------- tree helpers ----------

template <typename F>
static void walk(DependencyObject const& o, F&& f, int depth = 0) {
    if (!o || depth > 60) return;
    if (!f(o, depth)) return;
    int n = VisualTreeHelper::GetChildrenCount(o);
    for (int i = 0; i < n; i++) walk(VisualTreeHelper::GetChild(o, i), f, depth + 1);
}

static std::wstring type_of(Obj const& o) {
    return std::wstring(get_class_name(o));
}

static FrameworkElement find_named(DependencyObject const& root, wchar_t const* name) {
    FrameworkElement hit{nullptr};
    walk(root, [&](DependencyObject const& o, int) {
        if (hit) return false;
        if (auto fe = o.try_as<FrameworkElement>(); fe && fe.Name() == name) hit = fe;
        return !hit;
    });
    return hit;
}

static FrameworkElement ancestor_of_type(DependencyObject o, wchar_t const* type) {
    for (int i = 0; o && i < 12; i++) {
        if (type_of(o) == type) return o.try_as<FrameworkElement>();
        o = VisualTreeHelper::GetParent(o);
    }
    return nullptr;
}

// ---------- surfaces ----------

/// The dock / tray surface: acrylic glass (blurs the desktop behind the
/// taskbar) or a plain colour, from the theme.
static Brush surface_brush() {
    auto& t = g_theme;
    if (t.glass) {
        AcrylicBrush b;
        b.BackgroundSource(AcrylicBackgroundSource::HostBackdrop);
        b.TintColor(rgb(t.tint));
        b.TintOpacity(t.alpha);
        b.TintLuminosityOpacity(box_value(t.alpha).as<IReference<double>>());
        b.FallbackColor(rgb(t.tint, uint8_t(160 + 95 * t.alpha)));
        return b;
    }
    return SolidColorBrush(rgb(t.tint, uint8_t(255 * t.alpha)));
}

/// 1 px glass edge: brighter at the top, fading down.
static Brush edge_brush() {
    LinearGradientBrush b;
    b.StartPoint({0, 0});
    b.EndPoint({0, 1});
    GradientStop top, bottom;
    top.Color(ColorHelper::FromArgb(0x47, 0xFF, 0xFF, 0xFF));
    top.Offset(0);
    bottom.Color(ColorHelper::FromArgb(0x14, 0xFF, 0xFF, 0xFF));
    bottom.Offset(1);
    b.GradientStops().Append(top);
    b.GradientStops().Append(bottom);
    return b;
}

// ---------- dock pill ----------

// The row is as wide as the screen, so the pill spans its visible buttons
// (Start .. last app), not the row itself.
static void place_pill(Dock& d) {
    auto rep = lock(d.repeater);
    auto root = lock(d.root);
    if (!rep || !root || !d.pill) return;
    double lo = 1e9, hi = -1e9;
    int n = VisualTreeHelper::GetChildrenCount(rep);
    for (int i = 0; i < n; i++) {
        auto fe = VisualTreeHelper::GetChild(rep, i).try_as<FrameworkElement>();
        if (!fe || fe.Visibility() == Visibility::Collapsed || fe.ActualWidth() < 1) continue;
        if (type_of(fe) == L"Taskbar.AugmentedEntryPointButton") continue; // widgets, hidden
        auto at = fe.TransformToVisual(root).TransformPoint({0, 0});
        if (at.X < -1000 || at.Y < -1000) continue; // recycled button parked off-screen by the repeater
        lo = (std::min)(lo, double(at.X));
        hi = (std::max)(hi, double(at.X) + fe.ActualWidth());
    }
    double w = hi > lo ? hi - lo + DOCK_PAD * 2 : 0;
    g_nLayout++;
    // Only touch it when it moved: setting it triggers another layout pass.
    if (std::fabs(d.pill.Width() - w) > 0.5 || std::fabs(d.pill.Margin().Left - (lo - DOCK_PAD)) > 0.5) {
        d.pill.Width(w);
        d.pill.Margin({lo - DOCK_PAD, DOCK_MARGIN, 0, DOCK_MARGIN});
        g_nPill++;
    }
}

static void remove_dock(Dock& d) {
    if (auto rep = lock(d.repeater)) {
        if (d.layout) rep.LayoutUpdated(d.layout);
        if (d.onMove) rep.RemoveHandler(UIElement::PointerMovedEvent(), d.onMove);
        if (d.onExit) rep.RemoveHandler(UIElement::PointerExitedEvent(), d.onExit);
    }
    if (auto root = lock(d.root)) {
        if (d.pill) {
            uint32_t i;
            if (root.Children().IndexOf(d.pill, i)) root.Children().RemoveAt(i);
        }
    }
    d = Dock{};
}

// ---------- zoom ----------

static Comp::Visual icon_visual(FrameworkElement const& icon) {
    auto v = Hosting::ElementCompositionPreview::GetElementVisual(icon);
    if (!v.ImplicitAnimations() && animations_on()) {
        auto c = v.Compositor();
        auto anim = c.CreateVector3KeyFrameAnimation();
        anim.Target(L"Scale");
        anim.InsertExpressionKeyFrame(1.0f, L"this.FinalValue", c.CreateCubicBezierEasingFunction({0.2f, 0}, {0, 1}));
        anim.Duration(std::chrono::milliseconds(ZOOM_MS));
        auto set = c.CreateImplicitAnimationCollection();
        set.Insert(L"Scale", anim);
        v.ImplicitAnimations(set);
    }
    // Grow upward from the bottom middle.
    v.CenterPoint(float3{float(icon.ActualWidth() / 2), float(icon.ActualHeight()), 0});
    return v;
}

static void zoom_to(DependencyObject const& relativeTo, double x) {
    auto rel = relativeTo.as<UIElement>();
    for (auto& b : g_buttons) {
        auto btn = lock(b.button);
        auto icon = lock(b.icon);
        if (!btn || !icon || !btn.XamlRoot()) continue;
        float s = 1;
        if (x >= 0) {
            auto at = btn.TransformToVisual(rel).TransformPoint({0, 0});
            double d = std::fabs(at.X + btn.ActualWidth() / 2 - x);
            if (d < ZOOM_REACH) {
                double t = std::cos(d / ZOOM_REACH * 3.14159265 / 2); // 1 at the pointer, 0 at the edge
                // Never taller than the space above the icon's bottom edge (the taskbar clips the rest).
                double h = icon.ActualHeight();
                double bottom = icon.TransformToVisual(rel).TransformPoint({0, 0}).Y + h;
                double cap = h > 0 ? (bottom - 1) / h - 1 : 0;
                s = 1 + float((std::min)(double(ZOOM_MAX), cap) * t * t);
            }
        }
        auto v = icon_visual(icon);
        if (std::fabs(v.Scale().x - s) > 0.01f) v.Scale(float3{s, s, 1});
    }
}

/// Stop an animation if one runs; Composition throws for a property that was never animated.
static void stop(Comp::Visual const& v, wchar_t const* prop) {
    try {
        v.StopAnimation(prop);
    } catch (...) {
    }
}

static void reset_icons() {
    for (auto& b : g_buttons) {
        try {
            if (auto icon = lock(b.icon)) {
                auto v = Hosting::ElementCompositionPreview::GetElementVisual(icon);
                v.ImplicitAnimations(nullptr);
                stop(v, L"Translation");
                v.Scale(float3{1, 1, 1});
            }
        }
        GUARD(L"reset icon")
    }
}

// ---------- bounce ----------

/// One soft bounce of the icon (app opened). Composition runs it, not this thread.
static void bounce(FrameworkElement const& icon) {
    Hosting::ElementCompositionPreview::SetIsTranslationEnabled(icon, true);
    auto v = Hosting::ElementCompositionPreview::GetElementVisual(icon);
    auto c = v.Compositor();
    auto up = c.CreateCubicBezierEasingFunction({0.2f, 0}, {0, 1});
    auto down = c.CreateCubicBezierEasingFunction({0.5f, 0}, {1, 1});
    auto a = c.CreateVector3KeyFrameAnimation();
    a.InsertKeyFrame(0.0f, float3{0, 0, 0});
    a.InsertKeyFrame(0.3f, float3{0, -9, 0}, up);
    a.InsertKeyFrame(0.6f, float3{0, 0, 0}, down);
    a.InsertKeyFrame(0.78f, float3{0, -3, 0}, up);
    a.InsertKeyFrame(1.0f, float3{0, 0, 0}, down);
    a.Duration(std::chrono::milliseconds(650));
    v.StartAnimation(L"Translation", a);
    g_nBounce++;
}

static void run_bounces() {
    auto list = std::move(g_bounces);
    g_bounces.clear();
    if (!(g_flags & STYLE) || !g_theme.bounce || !animations_on()) return;
    for (auto& w : list) {
        auto ind = lock(w);
        if (!ind) continue;
        auto btn = ancestor_of_type(ind, L"Taskbar.TaskListButton");
        if (!btn) continue;
        if (auto icon = find_named(btn, L"Icon")) bounce(icon);
    }
}

// ---------- tray on hover ----------

static void show_tray(Tray& t, bool show) {
    auto frame = lock(t.frame);
    if (!frame) return;
    t.shown = show;
    set_local(frame, UIElement::VisibilityProperty(), box_value(show ? Visibility::Visible : Visibility::Collapsed));
    if (t.zone) t.zone.IsHitTestVisible(!show);
    if (show && animations_on()) {
        // Slide up and fade in from the corner.
        Hosting::ElementCompositionPreview::SetIsTranslationEnabled(frame, true);
        auto v = Hosting::ElementCompositionPreview::GetElementVisual(frame);
        auto c = v.Compositor();
        auto ease = c.CreateCubicBezierEasingFunction({0.2f, 0}, {0, 1});
        auto slide = c.CreateVector3KeyFrameAnimation();
        slide.InsertKeyFrame(0, float3{0, 12, 0});
        slide.InsertKeyFrame(1, float3{0, 0, 0}, ease);
        slide.Duration(std::chrono::milliseconds(220));
        auto fade = c.CreateScalarKeyFrameAnimation();
        fade.InsertKeyFrame(0, 0);
        fade.InsertKeyFrame(1, 1, ease);
        fade.Duration(std::chrono::milliseconds(220));
        v.StartAnimation(L"Translation", slide);
        v.StartAnimation(L"Opacity", fade);
    }
}

static void remove_tray(Tray& t) {
    if (t.hideTimer) {
        t.hideTimer.Stop();
        if (t.tick) t.hideTimer.Tick(t.tick);
    }
    if (auto f = lock(t.frame)) {
        auto v = Hosting::ElementCompositionPreview::GetElementVisual(f);
        stop(v, L"Translation");
        stop(v, L"Opacity");
        v.Opacity(1);
    }
    if (t.zone) {
        if (t.zoneEnter) t.zone.PointerEntered(t.zoneEnter);
        if (auto host = lock(t.host)) {
            uint32_t i;
            if (host.Children().IndexOf(t.zone, i)) host.Children().RemoveAt(i);
        }
    }
    t = Tray{};
}

static Tray* tray_for(FrameworkElement const& frame) {
    for (auto& t : g_trays) {
        if (same(lock(t.frame), frame)) return &t;
    }
    return nullptr;
}

/// Tray hidden until the mouse reaches the bottom-right corner, then shown
/// as its own glass pill; hidden again a moment after the mouse leaves it.
static void setup_tray(FrameworkElement const& frame, Panel const& host) {
    Tray* t = tray_for(frame);
    if (!g_theme.tray) {
        if (t) remove_tray(*t);
        set_local(frame, UIElement::VisibilityProperty(), box_value(Visibility::Collapsed));
        return;
    }
    // Its row of icons becomes a pill.
    if (auto grid = find_named(frame, L"SystemTrayFrameGrid")) {
        if (auto sp = grid.try_as<StackPanel>()) {
            set_local(sp, Panel::BackgroundProperty(), surface_brush());
            set_local(sp, StackPanel::CornerRadiusProperty(), box_value(CornerRadiusHelper::FromUniformRadius(g_theme.radius)));
            set_local(sp, StackPanel::BorderBrushProperty(), edge_brush());
            set_local(sp, StackPanel::BorderThicknessProperty(), box_value(ThicknessHelper::FromUniformLength(1)));
            set_local(sp, StackPanel::PaddingProperty(), box_value(ThicknessHelper::FromLengths(6, 0, 6, 0)));
        }
    }
    set_local(frame, FrameworkElement::MarginProperty(), box_value(ThicknessHelper::FromLengths(0, DOCK_MARGIN, 8, DOCK_MARGIN)));
    if (t) {
        if (!t->shown) set_local(frame, UIElement::VisibilityProperty(), box_value(Visibility::Collapsed));
        return;
    }
    Tray& n = g_trays.emplace_back();
    n.frame = make_weak(frame);
    n.host = make_weak(host);
    Border zone;
    zone.Name(L"WispTrayCorner");
    zone.Width(TRAY_ZONE);
    zone.HorizontalAlignment(HorizontalAlignment::Right);
    zone.VerticalAlignment(VerticalAlignment::Stretch);
    zone.Background(SolidColorBrush(ColorHelper::FromArgb(0, 0, 0, 0))); // transparent but hit-testable
    if (auto g = host.try_as<Grid>()) {
        if (auto cols = g.ColumnDefinitions().Size(); cols > 1) {
            Grid::SetColumn(zone, 0);
            Grid::SetColumnSpan(zone, cols);
        }
    }
    host.Children().Append(zone);
    n.zone = zone;
    auto fw = make_weak(frame);
    n.zoneEnter = zone.PointerEntered([fw](Obj const&, Input::PointerRoutedEventArgs const&) {
        try {
            if (auto f = lock(fw); f && (g_flags & STYLE)) {
                if (Tray* t = tray_for(f)) {
                    show_tray(*t, true);
                    t->hideTimer.Start(); // checks when the mouse has gone
                }
            }
        }
        GUARD(L"tray show")
    });
    n.hideTimer = DispatcherTimer();
    n.hideTimer.Interval(std::chrono::milliseconds(TRAY_HIDE_MS));
    // While the tray is out, check now and then whether the mouse is still on it
    // (leaving the taskbar quickly doesn't always send PointerExited).
    n.tick = n.hideTimer.Tick([fw](Obj const& s, Obj const&) {
        try {
            auto f = lock(fw);
            Tray* t = f ? tray_for(f) : nullptr;
            if (!t || !t->shown) {
                s.as<DispatcherTimer>().Stop();
                return;
            }
            POINT p{};
            RECT r{};
            HWND bar = FindWindowW(L"Shell_TrayWnd", nullptr);
            if (GetCursorPos(&p) && bar && GetWindowRect(bar, &r)) {
                double scale = f.XamlRoot() ? f.XamlRoot().RasterizationScale() : 1.0;
                double w = (f.ActualWidth() + 16) * scale;
                if (p.y >= r.top && p.x >= r.right - w) return; // still over the tray
            }
            s.as<DispatcherTimer>().Stop();
            show_tray(*t, false);
        }
        GUARD(L"tray hide")
    });
    show_tray(n, false);
}

// ---------- apply / clear ----------

/// Undo everything. Each step on its own, so one failure can't leave the rest applied.
static void clear_all() {
    for (auto& [w, p] : g_touched) {
        try {
            if (auto o = lock(w)) o.ClearValue(p);
        }
        GUARD(L"clear value")
    }
    g_touched.clear();
    for (auto& d : g_docks) {
        try {
            remove_dock(d);
        }
        GUARD(L"remove dock")
    }
    g_docks.clear();
    for (auto& t : g_trays) {
        try {
            remove_tray(t);
        }
        GUARD(L"remove tray")
    }
    g_trays.clear();
    reset_icons();
    g_buttons.clear();
}

static bool is_button(std::wstring const& t) {
    return t == L"Taskbar.TaskListButton" || t == L"Taskbar.ExperienceToggleButton";
}

/// Bigger icon, rounder hover highlight, dot instead of a dash.
static void style_button(FrameworkElement const& btn) {
    auto& t = g_theme;
    double slot = (std::max)(44.0, t.icon + 16);
    set_local(btn, FrameworkElement::WidthProperty(), box_value(slot));
    walk(btn, [&](DependencyObject const& o, int depth) {
        if (depth == 0) return true;
        auto fe = o.try_as<FrameworkElement>();
        if (!fe) return true;
        auto name = fe.Name();
        if (name == L"Icon") {
            set_local(fe, FrameworkElement::WidthProperty(), box_value(t.icon));
            set_local(fe, FrameworkElement::HeightProperty(), box_value(t.icon));
        } else if (name == L"BackgroundElement") {
            if (auto b = fe.try_as<Border>()) {
                set_local(b, Border::CornerRadiusProperty(), box_value(CornerRadiusHelper::FromUniformRadius(HOVER_RADIUS)));
            }
        } else if (name == L"RunningIndicator" && t.dots) {
            if (auto r = fe.try_as<Shapes::Rectangle>()) {
                set_local(r, FrameworkElement::WidthProperty(), box_value(DOT));
                set_local(r, FrameworkElement::HeightProperty(), box_value(DOT));
                set_local(r, Shapes::Rectangle::RadiusXProperty(), box_value(DOT / 2));
                set_local(r, Shapes::Rectangle::RadiusYProperty(), box_value(DOT / 2));
            }
        }
        return true;
    });
}

/// The wide search box becomes a plain search icon like the other buttons.
static void style_search(FrameworkElement const& box) {
    auto& t = g_theme;
    double slot = (std::max)(44.0, t.icon + 16);
    if (auto outer = ancestor_of_type(box, L"SearchUx.SearchUI.SearchButtonControl")) {
        set_local(outer, FrameworkElement::WidthProperty(), box_value(slot));
    }
    set_local(box, FrameworkElement::WidthProperty(), box_value(slot));
    set_local(box, FrameworkElement::MinWidthProperty(), box_value(0.0));
    walk(box, [&](DependencyObject const& o, int depth) {
        if (depth == 0) return true;
        auto fe = o.try_as<FrameworkElement>();
        if (!fe) return true;
        auto name = fe.Name();
        if (name == L"SearchBoxButtonRootPanel") {
            set_local(fe, FrameworkElement::WidthProperty(), box_value(slot));
            set_local(fe, FrameworkElement::MinWidthProperty(), box_value(0.0));
        } else if (name == L"BackgroundElement") {
            // The box's own fill. Its visual states re-set the colour, so hide the layer.
            set_local(fe, UIElement::VisibilityProperty(), box_value(Visibility::Collapsed));
        } else if (name == L"Icon") {
            double s = std::round(t.icon * 0.8);
            set_local(fe, FrameworkElement::WidthProperty(), box_value(s));
            set_local(fe, FrameworkElement::HeightProperty(), box_value(s));
            set_local(fe, FrameworkElement::HorizontalAlignmentProperty(), box_value(HorizontalAlignment::Center));
            set_local(fe, FrameworkElement::MarginProperty(), box_value(ThicknessHelper::FromUniformLength(0)));
        } else if (name == L"SearchBoxTextBlock") {
            set_local(fe, UIElement::VisibilityProperty(), box_value(Visibility::Collapsed));
        }
        return true;
    });
}

static void refresh() {
    g_refreshQueued = false;
    g_nRefresh++;
    // Drop frames that are gone (Explorer closed a taskbar).
    std::erase_if(g_frames, [](auto& w) { return !lock(w); });
    std::erase_if(g_buttons, [](auto& b) { return !lock(b.button) || !lock(b.icon); });
    if (!(g_flags & STYLE)) {
        clear_all();
        return;
    }
    if (!g_loadedAt) g_loadedAt = GetTickCount64();
    auto collapsed = box_value(Visibility::Collapsed);
    for (auto& wf : g_frames) {
        auto frame = lock(wf);
        if (!frame || !frame.XamlRoot()) continue;
        auto content = frame.XamlRoot().Content();
        // A light dock needs the taskbar's dark glyphs (search, Task View, tray), a dark one the light glyphs.
        if (auto mode = text_theme(g_theme); mode != ElementTheme::Default) {
            if (auto host = content.try_as<FrameworkElement>()) set_local(host, FrameworkElement::RequestedThemeProperty(), box_value(mode));
        }
        FrameworkElement repeater{nullptr};
        walk(content, [&](DependencyObject const& o, int) {
            auto fe = o.try_as<FrameworkElement>();
            if (!fe) return true;
            auto name = fe.Name();
            auto type = type_of(fe);
            if (name == L"BackgroundFill" || name == L"BackgroundStroke" || name == L"ScreenEdgeStroke" ||
                type == L"Taskbar.AugmentedEntryPointButton") {
                // Taskbar background and edges, and the widgets button (Win+W still works).
                set_local(fe, UIElement::VisibilityProperty(), collapsed);
                return false;
            } else if (type == L"SystemTray.SystemTrayFrame") {
                if (auto host = VisualTreeHelper::GetParent(fe).try_as<Panel>()) setup_tray(fe, host);
                return false;
            } else if (name == L"TaskbarFrameRepeater" && !repeater) {
                repeater = fe;
            } else if (type == L"SearchUx.SearchUI.SearchBoxButton") {
                if (g_theme.search) style_search(fe);
                return false;
            } else if (is_button(type)) {
                style_button(fe);
                if (auto icon = find_named(fe, L"Icon")) {
                    bool known = false;
                    for (auto& b : g_buttons) known |= same(lock(b.button), fe);
                    if (!known) g_buttons.push_back({make_weak(fe), make_weak(icon)});
                }
                return false;
            }
            return true;
        });
        if (!repeater) continue;
        auto root = VisualTreeHelper::GetParent(repeater).try_as<Panel>();
        if (!root) continue;

        Dock* dock = nullptr;
        for (auto& d : g_docks) {
            if (same(lock(d.frame), frame)) dock = &d;
        }
        if (dock && !same(lock(dock->repeater), repeater)) {
            remove_dock(*dock);
            dock->frame = make_weak(frame);
        }
        if (!dock) dock = &g_docks.emplace_back(), dock->frame = make_weak(frame);
        if (!dock->pill) {
            dock->repeater = make_weak(repeater);
            dock->root = make_weak(root);
            Border pill;
            pill.Name(L"WispDock");
            pill.CornerRadius(CornerRadiusHelper::FromUniformRadius(g_theme.radius));
            pill.HorizontalAlignment(HorizontalAlignment::Left);
            pill.VerticalAlignment(VerticalAlignment::Stretch);
            pill.IsHitTestVisible(false);
            pill.Background(surface_brush());
            pill.BorderThickness(ThicknessHelper::FromUniformLength(1));
            pill.BorderBrush(edge_brush());
            if (auto g = root.try_as<Grid>()) {
                auto cols = g.ColumnDefinitions().Size();
                auto rows = g.RowDefinitions().Size();
                if (cols > 1) Grid::SetColumnSpan(pill, cols);
                if (rows > 1) Grid::SetRowSpan(pill, rows);
            }
            root.Children().InsertAt(0, pill);
            dock->pill = pill;
            // Buttons move when apps open or close; follow them after each layout pass.
            dock->layout = repeater.LayoutUpdated([](Obj const&, Obj const&) {
                try {
                    for (auto& d : g_docks) place_pill(d);
                }
                GUARD(L"layout")
            });
            dock->onMove = box_value(Input::PointerEventHandler([](Obj const& s, Input::PointerRoutedEventArgs const& e) {
                try {
                    if (!(g_flags & ZOOM)) return;
                    auto rep = s.as<UIElement>();
                    zoom_to(rep, e.GetCurrentPoint(rep).Position().X);
                }
                GUARD(L"zoom")
            }));
            dock->onExit = box_value(Input::PointerEventHandler([](Obj const& s, Input::PointerRoutedEventArgs const&) {
                try {
                    zoom_to(s.as<DependencyObject>(), -1);
                }
                GUARD(L"zoom out")
            }));
            repeater.AddHandler(UIElement::PointerMovedEvent(), dock->onMove, true);
            repeater.AddHandler(UIElement::PointerExitedEvent(), dock->onExit, true);
        }
        place_pill(*dock);
    }
    if (!(g_flags & ZOOM)) reset_icons();
}

static void queue_refresh() {
    if (g_wnd && !g_refreshQueued) {
        g_refreshQueued = true;
        PostMessageW(g_wnd, WM_TAP_REFRESH, 0, 0);
    }
}

// ---------- tree dump (for finding element names on new Windows builds) ----------

static void dump() {
    wchar_t path[MAX_PATH];
    GetTempPathW(MAX_PATH, path);
    wcscat_s(path, L"wisp-taskbar-tree.txt");
    FILE* f = nullptr;
    if (_wfopen_s(&f, path, L"w, ccs=UTF-8") || !f) return;
    fwprintf(f, L"frames: %zu, docks: %zu, trays: %zu, buttons: %zu, flags: %u, thread: %lu\n", g_frames.size(), g_docks.size(),
             g_trays.size(), g_buttons.size(), g_flags, GetCurrentThreadId());
    fwprintf(f, L"layout callbacks: %llu, pill moves: %llu, refreshes: %llu, tree changes: %llu, bounces: %llu\n", g_nLayout, g_nPill,
             g_nRefresh, g_nTree, g_nBounce);
    fwprintf(f, L"theme: glass=%d tint=%06x alpha=%.2f radius=%.0f icon=%.0f dots=%d search=%d tray=%d bounce=%d\n", g_theme.glass,
             g_theme.tint, g_theme.alpha, g_theme.radius, g_theme.icon, g_theme.dots, g_theme.search, g_theme.tray, g_theme.bounce);
    fflush(f);
    for (auto& wf : g_frames) try {
        auto frame = lock(wf);
        if (!frame) {
            fwprintf(f, L"(frame gone)\n");
            continue;
        }
        DependencyObject content = frame;
        if (auto xr = frame.XamlRoot(); xr && xr.Content()) content = xr.Content();
        walk(content, [&](DependencyObject const& o, int depth) {
            auto fe = o.try_as<FrameworkElement>();
            std::wstring line(depth * 2, L' ');
            line += type_of(o);
            if (fe) {
                auto n = fe.Name();
                if (!n.empty()) line += L" #" + std::wstring(n);
                double x = -1, y = -1;
                try {
                    auto p = fe.TransformToVisual(content.as<UIElement>()).TransformPoint({0, 0});
                    x = p.X;
                    y = p.Y;
                } catch (...) {
                }
                wchar_t buf[128];
                swprintf_s(buf, L"  x=%.0f y=%.0f w=%.0f h=%.0f%s", x, y, fe.ActualWidth(), fe.ActualHeight(),
                           fe.Visibility() == Visibility::Collapsed ? L" collapsed" : L"");
                line += buf;
            }
            fwprintf(f, L"%s\n", line.c_str());
            return true;
        });
        fwprintf(f, L"----\n");
    } catch (hresult_error const& e) {
        fwprintf(f, L"error: %s\n", e.message().c_str());
    }
    fclose(f);
}

// ---------- message window (lives on the XAML thread) ----------

static LRESULT CALLBACK wnd_proc(HWND h, UINT msg, WPARAM wp, LPARAM lp) {
    try {
        switch (msg) {
        case WM_TAP_SET:
            g_flags = unsigned(wp) & (STYLE | ZOOM);
            if (!(g_flags & STYLE)) g_flags = 0; // zoom needs the dock
            refresh();
            return 1;
        case WM_COPYDATA: {
            auto cd = reinterpret_cast<COPYDATASTRUCT const*>(lp);
            if (!cd || cd->dwData != COPY_THEME || !cd->lpData) break;
            g_theme = parse_theme(std::wstring_view(static_cast<wchar_t const*>(cd->lpData), cd->cbData / sizeof(wchar_t)));
            // Rebuild with the new look.
            unsigned flags = g_flags;
            clear_all();
            g_flags = flags;
            refresh();
            return 1;
        }
        case WM_TAP_DUMP:
            dump();
            return 1;
        case WM_TAP_VERSION:
            return LRESULT(g_version);
        case WM_TAP_REFRESH:
            refresh();
            return 0;
        case WM_TAP_BOUNCE:
            run_bounces();
            return 0;
        case WM_TAP_RETIRE: {
            g_flags = 0;
            g_retired = true;
            clear_all();
            g_frames.clear();
            DestroyWindow(h);
            g_wnd = nullptr;
            if (g_tree && g_self) {
                std::thread([tree = g_tree, self = g_self] { tree->UnadviseVisualTreeChange(self.get()); }).detach();
            }
            return 1;
        }
        }
    }
    // Never let an error reach Explorer.
    GUARD(L"message")
    return DefWindowProcW(h, msg, wp, lp);
}

static void ensure_window() {
    if (g_wnd || g_retired) return;
    // An older copy of this add-on in the same Explorer hands over first.
    while (HWND old = FindWindowExW(HWND_MESSAGE, nullptr, WINDOW_CLASS, nullptr)) {
        if (!SendMessageW(old, WM_TAP_RETIRE, 0, 0)) break;
    }
    WNDCLASSW wc{};
    wc.lpfnWndProc = wnd_proc;
    wc.hInstance = reinterpret_cast<HINSTANCE>(&__ImageBase);
    wc.lpszClassName = WINDOW_CLASS;
    RegisterClassW(&wc);
    g_wnd = CreateWindowExW(0, WINDOW_CLASS, L"", 0, 0, 0, 0, 0, HWND_MESSAGE, nullptr, wc.hInstance, nullptr);
    // Wisp sends the theme with WM_COPYDATA from a lower-or-equal process.
    ChangeWindowMessageFilterEx(g_wnd, WM_COPYDATA, MSGFLT_ALLOW, nullptr);
}

// ---------- the TAP object ----------

struct Tap : implements<Tap, IObjectWithSite, IVisualTreeServiceCallback2> {
    com_ptr<IUnknown> site;

    HRESULT STDMETHODCALLTYPE SetSite(IUnknown* s) noexcept override {
        try {
            site.copy_from(s);
            if (!s) return S_OK;
            g_diag = site.as<IXamlDiagnostics>();
            BSTR init = nullptr;
            if (SUCCEEDED(g_diag->GetInitializationData(&init)) && init) {
                wchar_t* rest = nullptr;
                g_flags = unsigned(wcstoul(init, &rest, 10)) & (STYLE | ZOOM);
                if (rest) g_version = wcstoul(rest, &rest, 10);
                if (rest) {
                    while (*rest == L' ') rest++;
                    g_theme = parse_theme(rest);
                }
                SysFreeString(init);
            }
            auto tree = site.as<IVisualTreeService3>();
            com_ptr<IVisualTreeServiceCallback2> self;
            self.copy_from(this);
            g_tree = tree;
            g_self = self;
            // Advising blocks until the UI thread answers, so not on this thread.
            std::thread([tree, self] { tree->AdviseVisualTreeChange(self.get()); }).detach();
            return S_OK;
        } catch (...) {
            return E_FAIL;
        }
    }

    HRESULT STDMETHODCALLTYPE GetSite(REFIID riid, void** out) noexcept override {
        if (!site) {
            *out = nullptr;
            return E_FAIL;
        }
        return site->QueryInterface(riid, out);
    }

    HRESULT STDMETHODCALLTYPE OnVisualTreeChange(ParentChildRelation, VisualElement element, VisualMutationType mutation) noexcept override {
        if (g_retired) return S_OK;
        g_nTree++;
        try {
            std::wstring_view type(element.Type ? element.Type : L"");
            std::wstring_view name(element.Name ? element.Name : L"");
            if (mutation == Add && type == L"Taskbar.TaskbarFrame") {
                // Our window lives on the taskbar's XAML thread so it can touch its elements.
                ensure_window();
                Obj obj{nullptr};
                if (SUCCEEDED(g_diag->GetIInspectableFromHandle(element.Handle, reinterpret_cast<::IInspectable**>(put_abi(obj))))) {
                    if (auto fe = obj.try_as<FrameworkElement>()) g_frames.push_back(make_weak(fe));
                }
            }
            // A running indicator appearing = an app just opened: bounce its icon
            // (not for the ones already there when the add-on loaded).
            if (mutation == Add && name == L"RunningIndicator" && g_wnd && g_loadedAt &&
                GetTickCount64() - g_loadedAt > BOUNCE_AFTER_MS) {
                Obj obj{nullptr};
                if (SUCCEEDED(g_diag->GetIInspectableFromHandle(element.Handle, reinterpret_cast<::IInspectable**>(put_abi(obj))))) {
                    if (auto fe = obj.try_as<FrameworkElement>()) {
                        g_bounces.push_back(make_weak(fe));
                        PostMessageW(g_wnd, WM_TAP_BOUNCE, 0, 0);
                    }
                }
            }
            if (type.starts_with(L"Taskbar.") || type.starts_with(L"SystemTray.") || type.starts_with(L"SearchUx.") ||
                type == L"Windows.UI.Xaml.Shapes.Rectangle") {
                queue_refresh();
            }
        }
        GUARD(L"tree change")
        return S_OK;
    }

    HRESULT STDMETHODCALLTYPE OnElementStateChanged(InstanceHandle, VisualElementState, LPCWSTR) noexcept override {
        return S_OK;
    }
};

struct Factory : implements<Factory, IClassFactory> {
    HRESULT STDMETHODCALLTYPE CreateInstance(IUnknown* outer, REFIID riid, void** out) noexcept override {
        *out = nullptr;
        if (outer) return CLASS_E_NOAGGREGATION;
        try {
            return make<Tap>()->QueryInterface(riid, out);
        } catch (...) {
            return E_OUTOFMEMORY;
        }
    }
    HRESULT STDMETHODCALLTYPE LockServer(BOOL) noexcept override { return S_OK; }
};

STDAPI DllGetClassObject(REFCLSID clsid, REFIID riid, void** out) {
    *out = nullptr;
    if (clsid != CLSID_WispTap) return CLASS_E_CLASSNOTAVAILABLE;
    try {
        return make<Factory>()->QueryInterface(riid, out);
    } catch (...) {
        return E_OUTOFMEMORY;
    }
}

// Explorer keeps it loaded; turning the style off clears it instead.
STDAPI DllCanUnloadNow() { return S_FALSE; }
