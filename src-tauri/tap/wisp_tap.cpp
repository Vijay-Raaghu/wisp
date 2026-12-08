// Wisp taskbar add-on (wisp-tap.dll).
//
// Wisp loads this into explorer.exe with InitializeXamlDiagnosticsEx, the
// public XAML Diagnostics API. It watches the Windows 11 taskbar's XAML tree
// and restyles the real taskbar in place:
//   - background, top line and tray area hidden,
//   - the app icons get a rounded, floating dock pill behind them,
//   - icons grow (macOS-style) while the mouse moves over the dock.
// Everything it changes is a local value or an element it added, so turning
// it off (Wisp quits, or the switch in Settings) clears exactly those and the
// taskbar is back to normal without restarting Explorer.
//
// Wisp talks to it through a message-only window, class "WispTapWindow":
//   WM_TAP_SET   wParam bit 0 = dock style, bit 1 = icon zoom (0 = all off)
//   WM_TAP_DUMP  writes the taskbar's XAML tree to %TEMP%\wisp-taskbar-tree.txt
//   WM_TAP_VERSION returns the build id Wisp passed when loading this copy
// A newer copy loaded into the same Explorer (Wisp was updated) tells the
// older one to clear its changes and stop (WM_TAP_RETIRE), so only one acts.
// Nothing runs between taskbar changes; zoom only reacts to pointer events.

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
using Obj = winrt::Windows::Foundation::IInspectable;

// {6E2A4C7B-1D3E-4B6F-8A9E-47B90E1F5C2D}; Wisp passes the same id.
static const CLSID CLSID_WispTap = {0x6e2a4c7b, 0x1d3e, 0x4b6f, {0x8a, 0x9e, 0x47, 0xb9, 0x0e, 0x1f, 0x5c, 0x2d}};

constexpr UINT WM_TAP_SET = WM_APP + 1;
constexpr UINT WM_TAP_DUMP = WM_APP + 2;
constexpr UINT WM_TAP_REFRESH = WM_APP + 3;
constexpr UINT WM_TAP_RETIRE = WM_APP + 4;
constexpr UINT WM_TAP_VERSION = WM_APP + 5;
constexpr wchar_t WINDOW_CLASS[] = L"WispTapWindow";
constexpr unsigned STYLE = 1, ZOOM = 2;

// Dock look.
constexpr double DOCK_MARGIN = 3;    // gap above and below the pill inside the 48 px taskbar
constexpr double DOCK_PAD = 6;       // pill padding left/right of the first/last icon
constexpr double DOCK_RADIUS = 14;
// Zoom: the hovered icon grows to 1 + ZOOM_MAX, neighbours less, within ZOOM_REACH px.
constexpr float ZOOM_MAX = 0.4f;
constexpr double ZOOM_REACH = 110;
constexpr int ZOOM_MS = 110;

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

extern "C" IMAGE_DOS_HEADER __ImageBase; // this DLL's module handle

static com_ptr<IXamlDiagnostics> g_diag;
static com_ptr<IVisualTreeService3> g_tree;
static com_ptr<IVisualTreeServiceCallback2> g_self;
static bool g_retired = false;
static unsigned long g_version = 0;
// Counters shown in the dump, to check the add-on stays idle.
static unsigned long long g_nLayout = 0, g_nPill = 0, g_nRefresh = 0, g_nTree = 0; // from Wisp's initialization data: "<flags> <build id>"
static HWND g_wnd = nullptr;
static unsigned g_flags = STYLE | ZOOM;
static bool g_refreshQueued = false;
static std::vector<weak_ref<FrameworkElement>> g_frames;
static std::vector<Dock> g_docks;
static std::vector<Button> g_buttons;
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

static std::wstring name_of(DependencyObject const& o) {
    auto fe = o.try_as<FrameworkElement>();
    return fe ? std::wstring(fe.Name()) : L"";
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
    if (!v.ImplicitAnimations()) {
        auto c = v.Compositor();
        auto anim = c.CreateVector3KeyFrameAnimation();
        anim.Target(L"Scale");
        anim.InsertExpressionKeyFrame(1.0f, L"this.FinalValue", c.CreateCubicBezierEasingFunction({0.2f, 0}, {0, 1}));
        anim.Duration(std::chrono::milliseconds(ZOOM_MS));
        auto set = c.CreateImplicitAnimationCollection();
        set.Insert(L"Scale", anim);
        v.ImplicitAnimations(set);
    }
    // Grow upward from the bottom middle, so the icon stays inside the taskbar.
    v.CenterPoint(float3{float(icon.ActualWidth() / 2), float(icon.ActualHeight()), 0});
    return v;
}

static void zoom_to(DependencyObject const& relativeTo, double x) {
    for (auto& b : g_buttons) {
        auto btn = lock(b.button);
        auto icon = lock(b.icon);
        if (!btn || !icon || !btn.XamlRoot()) continue;
        float s = 1;
        if (x >= 0) {
            auto at = btn.TransformToVisual(relativeTo.as<UIElement>()).TransformPoint({0, 0});
            double d = std::fabs(at.X + btn.ActualWidth() / 2 - x);
            if (d < ZOOM_REACH) {
                double t = std::cos(d / ZOOM_REACH * 3.14159265 / 2); // 1 at the pointer, 0 at the edge
                s = 1 + ZOOM_MAX * float(t * t);
            }
        }
        auto v = icon_visual(icon);
        if (std::fabs(v.Scale().x - s) > 0.01f) v.Scale(float3{s, s, 1});
    }
}

static void reset_zoom() {
    for (auto& b : g_buttons) {
        if (auto icon = lock(b.icon)) {
            auto v = Hosting::ElementCompositionPreview::GetElementVisual(icon);
            v.ImplicitAnimations(nullptr);
            v.Scale(float3{1, 1, 1});
        }
    }
}

// ---------- apply / clear ----------

static void clear_all() {
    for (auto& d : g_docks) remove_dock(d);
    g_docks.clear();
    reset_zoom();
    for (auto& [w, p] : g_touched) {
        if (auto o = lock(w)) o.ClearValue(p);
    }
    g_touched.clear();
}

static bool is_button(std::wstring const& t) {
    return t == L"Taskbar.TaskListButton" || t == L"Taskbar.ExperienceToggleButton" ||
           t == L"Taskbar.SearchBoxButton" || t == L"Taskbar.AugmentedEntryPointButton";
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
    auto collapsed = box_value(Visibility::Collapsed);
    for (auto& wf : g_frames) {
        auto frame = lock(wf);
        if (!frame || !frame.XamlRoot()) continue;
        auto content = frame.XamlRoot().Content();
        FrameworkElement repeater{nullptr};
        Brush fill{nullptr};
        walk(content, [&](DependencyObject const& o, int) {
            auto fe = o.try_as<FrameworkElement>();
            if (!fe) return true;
            auto name = fe.Name();
            auto type = type_of(fe);
            if (name == L"BackgroundFill" || name == L"BackgroundStroke" || name == L"ScreenEdgeStroke") {
                if (auto r = fe.try_as<Shapes::Shape>(); r && name == L"BackgroundFill" && r.Fill()) fill = r.Fill();
                set_local(fe, UIElement::VisibilityProperty(), collapsed);
            } else if (type == L"SystemTray.SystemTrayFrame" || type == L"Taskbar.AugmentedEntryPointButton") {
                // Dock only: tray, clock and the widgets button go (Win+A, Win+N, Win+W still work).
                set_local(fe, UIElement::VisibilityProperty(), collapsed);
                return false;
            } else if (name == L"TaskbarFrameRepeater" && !repeater) {
                repeater = fe;
            } else if (is_button(type)) {
                auto icon = find_named(fe, L"Icon");
                if (icon) {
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
            pill.CornerRadius(CornerRadiusHelper::FromUniformRadius(DOCK_RADIUS));
            pill.HorizontalAlignment(HorizontalAlignment::Left);
            pill.VerticalAlignment(VerticalAlignment::Stretch);
            pill.IsHitTestVisible(false);
            pill.Background(fill ? fill : SolidColorBrush(winrt::Windows::UI::ColorHelper::FromArgb(0xB0, 0x20, 0x20, 0x22)));
            pill.BorderThickness(ThicknessHelper::FromUniformLength(1));
            pill.BorderBrush(SolidColorBrush(winrt::Windows::UI::ColorHelper::FromArgb(0x30, 0xFF, 0xFF, 0xFF)));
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
    if (!(g_flags & ZOOM)) reset_zoom();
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
    fwprintf(f, L"frames: %zu, docks: %zu, buttons: %zu, flags: %u, thread: %lu\n", g_frames.size(), g_docks.size(), g_buttons.size(), g_flags, GetCurrentThreadId());
    fwprintf(f, L"layout callbacks: %llu, pill moves: %llu, refreshes: %llu, tree changes: %llu\n", g_nLayout, g_nPill, g_nRefresh, g_nTree);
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
                double x = -1;
                try {
                    x = fe.TransformToVisual(content.as<UIElement>()).TransformPoint({0, 0}).X;
                } catch (...) {
                }
                wchar_t buf[128];
                swprintf_s(buf, L"  x=%.0f w=%.0f h=%.0f%s", x, fe.ActualWidth(), fe.ActualHeight(),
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
        case WM_TAP_DUMP:
            dump();
            return 1;
        case WM_TAP_VERSION:
            return LRESULT(g_version);
        case WM_TAP_REFRESH:
            refresh();
            return 0;
        case WM_TAP_RETIRE: {
            g_flags = 0;
            g_retired = true;
            clear_all();
            g_frames.clear();
            g_buttons.clear();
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
                if (rest) g_version = wcstoul(rest, nullptr, 10);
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
            if (mutation == Add && type == L"Taskbar.TaskbarFrame") {
                // Our window lives on the taskbar's XAML thread so it can touch its elements.
                ensure_window();
                Obj obj{nullptr};
                if (SUCCEEDED(g_diag->GetIInspectableFromHandle(element.Handle, reinterpret_cast<::IInspectable**>(put_abi(obj))))) {
                    if (auto fe = obj.try_as<FrameworkElement>()) g_frames.push_back(make_weak(fe));
                }
            }
            if (type.starts_with(L"Taskbar.") || type.starts_with(L"SystemTray.") || type == L"Windows.UI.Xaml.Shapes.Rectangle") {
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
