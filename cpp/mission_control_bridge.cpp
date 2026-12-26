// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

#include <Application.h>
#include <Bitmap.h>
#include <Deskbar.h>
#include <Entry.h>
#include <File.h>
#include <Font.h>
#include <InterfaceDefs.h>
#include <Locker.h>
#include <Message.h>
#include <MessageFilter.h>
#include <Messenger.h>
#include <NodeInfo.h>
#include <OS.h>
#include <Rect.h>
#include <Roster.h>
#include <Screen.h>
#include <String.h>
#include <View.h>
#include <Window.h>

#include <algorithm>
#include <atomic>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <deque>
#include <dlfcn.h>
#include <mutex>
#include <unistd.h>
#include <utility>

// Exact ABI-matching declarations from RenkuOS headers/private/interface/WindowInfo.h
struct window_info {
	team_id		team;
	int32		server_token;
	int32		thread;
	int32		client_token;
	int32		client_port;
	uint32		workspaces;
	int32		layer;
	uint32		feel;
	uint32		flags;
	int32		window_left;
	int32		window_top;
	int32		window_right;
	int32		window_bottom;
	int32		show_hide_level;
	bool		is_mini;
} _PACKED;

struct client_window_info : window_info {
	float		tab_height;
	float		border_size;
	char		name[0];
} _PACKED;

enum window_action {
	B_MINIMIZE_WINDOW,
	B_BRING_TO_FRONT
};

extern void do_window_action(int32 window_id, int32 action, BRect zoomRect, bool zoom);
extern client_window_info* get_window_info(int32 token);

namespace BPrivate {
extern status_t get_window_order(int32 workspace, int32** _tokens, int32* _count);
extern void get_workspaces_layout(uint32* _columns, uint32* _rows);
extern void set_workspaces_layout(uint32 columns, uint32 rows);
enum {
	WINDOW_PREVIEW_FIT			= 0x01,
	WINDOW_PREVIEW_DECORATOR	= 0x02
};
extern status_t get_window_preview(int32 windowToken, BBitmap* bitmap,
	uint32 flags = 0, BRect* _used = nullptr);
extern status_t keep_window_previews(bool keep);
}

namespace {

struct ScopedBApp {
	BApplication* owned = nullptr;
	explicit ScopedBApp(const char* sig) {
		if (be_app == nullptr) {
			owned = new BApplication(sig);
		}
	}
	~ScopedBApp() {
		delete owned;
	}
};

static bool
is_ignored_team(team_id team, team_id selfTeam, char* outAppName, size_t appNameCap)
{
	if (outAppName != nullptr && appNameCap > 0)
		outAppName[0] = '\0';

	if (team <= 0 || team == selfTeam)
		return true;

	app_info info;
	if (be_roster == nullptr || be_roster->GetRunningAppInfo(team, &info) != B_OK)
		return false;

	if (std::strcmp(info.signature, "application/x-vnd.Be-TSKB") == 0
		|| std::strcmp(info.signature, "application/x-vnd.RenkuOS-Deskbar") == 0
		|| std::strcmp(info.signature, "application/x-vnd.RenkuOS-MissionControl") == 0
		|| std::strcmp(info.signature, "application/x-vnd.RenkuOS-ControlCenter") == 0
		|| std::strcmp(info.signature, "application/x-vnd.RenkuOS-NotificationCenter") == 0) {
		return true;
	}

	if (outAppName != nullptr && appNameCap > 0) {
		std::strncpy(outAppName, info.ref.name, appNameCap - 1);
		outAppName[appNameCap - 1] = '\0';
	}
	return false;
}

static bool
is_candidate_window(const client_window_info* info, team_id selfTeam,
	char* outAppName, size_t appNameCap)
{
	if (info == nullptr)
		return false;
	if (info->feel != B_NORMAL_WINDOW_FEEL)
		return false;
	if (info->show_hide_level > 0 && !info->is_mini)
		return false;
	int32 w = info->window_right - info->window_left;
	int32 h = info->window_bottom - info->window_top;
	if (w < 40 || h < 30)
		return false;
	if (is_ignored_team(info->team, selfTeam, outAppName, appNameCap))
		return false;
	// Exclude Tracker's full-screen Desktop window (named "Desktop" with no tab)
	if (info->tab_height <= 0.0f && info->border_size <= 0.0f
		&& std::strcmp(info->name, "Desktop") == 0) {
		return true == false;
	}
	return true;
}

typedef status_t (*SetWindowWorkspacesFn)(int32, uint32);
typedef status_t (*SnapWindowFn)(int32, BRect);
typedef status_t (*BounceWorkspaceEdgeFn)(int32, int32);

static const uint32 kMsgSwitchWorkspace = 'MCsw';
static const uint32 kMsgToggleDismiss = 'MCtg';
static const uint32 kMsgSetDeskbarSlideHidden = 'RShd';
static std::mutex gIpcMutex;
static std::deque<std::pair<int32_t, int32_t>> gPendingSwitches;
static std::atomic<bool> gPendingDismiss{false};
static bool gIpcFilterInstalled = false;

class MissionControlIpcFilter : public BMessageFilter {
public:
	MissionControlIpcFilter()
		:
		BMessageFilter(B_ANY_DELIVERY, B_ANY_SOURCE)
	{
	}

	filter_result Filter(BMessage* message, BHandler** /*target*/) override
	{
		if (message != nullptr && message->what == kMsgSwitchWorkspace) {
			int32 dx = 0;
			int32 dy = 0;
			message->FindInt32("dx", &dx);
			message->FindInt32("dy", &dy);
			if (dx != 0 || dy != 0) {
				std::lock_guard<std::mutex> lock(gIpcMutex);
				if (gPendingSwitches.size() < 8)
					gPendingSwitches.emplace_back(dx, dy);
			}
			return B_SKIP_MESSAGE;
		}
		if (message != nullptr && message->what == kMsgToggleDismiss) {
			gPendingDismiss.store(true, std::memory_order_release);
			return B_SKIP_MESSAGE;
		}
		return B_DISPATCH_MESSAGE;
	}
};

static BounceWorkspaceEdgeFn
resolve_bounce_workspace_edge()
{
	static bool lookedUp = false;
	static BounceWorkspaceEdgeFn fn = nullptr;
	if (!lookedUp) {
		lookedUp = true;
		fn = reinterpret_cast<BounceWorkspaceEdgeFn>(
			dlsym(RTLD_DEFAULT, "_ZN8BPrivate21bounce_workspace_edgeEii"));
	}
	return fn;
}

static SetWindowWorkspacesFn
resolve_set_window_workspaces()
{
	static bool lookedUp = false;
	static SetWindowWorkspacesFn fn = nullptr;
	if (!lookedUp) {
		lookedUp = true;
		fn = reinterpret_cast<SetWindowWorkspacesFn>(
			dlsym(RTLD_DEFAULT, "_ZN8BPrivate21set_window_workspacesEij"));
	}
	return fn;
}

static SnapWindowFn
resolve_snap_window()
{
	static bool lookedUp = false;
	static SnapWindowFn fn = nullptr;
	if (!lookedUp) {
		lookedUp = true;
		fn = reinterpret_cast<SnapWindowFn>(
			dlsym(RTLD_DEFAULT, "_ZN8BPrivate11snap_windowEi5BRect"));
	}
	return fn;
}

} // namespace

extern "C" {

struct McDesktopMetrics {
	float screen_w;
	float screen_h;
	float deskbar_x;
	float deskbar_y;
	float deskbar_w;
	float deskbar_h;
	uint8_t has_deskbar;
	uint8_t desktop_bg_r;
	uint8_t desktop_bg_g;
	uint8_t desktop_bg_b;
};

struct McWindowInfo {
	int32_t token;
	int32_t team;
	uint32_t workspaces;
	float frame_x;
	float frame_y;
	float frame_w;
	float frame_h;
	uint8_t is_minimized;
	uint8_t is_active;
	char title[256];
	char app_name[128];
};

static bool
find_visible_deskbar_window(int32 workspace, int32* outToken, BRect* outFrame)
{
	if (be_roster == nullptr)
		return false;
	int32* tokens = nullptr;
	int32 count = 0;
	if (BPrivate::get_window_order(workspace, &tokens, &count) != B_OK
		|| tokens == nullptr || count <= 0) {
		free(tokens);
		return false;
	}

	int32 bestToken = -1;
	BRect bestFrame;
	float bestArea = -1.0f;

	for (int32 i = 0; i < count; i++) {
		client_window_info* info = get_window_info(tokens[i]);
		if (info == nullptr)
			continue;
		if (info->show_hide_level != 0 || info->is_mini) {
			free(info);
			continue;
		}
		app_info ai;
		if (be_roster->GetRunningAppInfo(info->team, &ai) == B_OK
			&& (std::strcmp(ai.signature, "application/x-vnd.Be-TSKB") == 0
				|| std::strcmp(ai.signature, "application/x-vnd.RenkuOS-Deskbar") == 0)) {
			float b = info->border_size > 0.0f ? info->border_size : 0.0f;
			float t = info->tab_height > 0.0f ? info->tab_height : 0.0f;
			float fx = static_cast<float>(info->window_left) - b;
			float fy = static_cast<float>(info->window_top) - b - t;
			float fw = static_cast<float>(info->window_right - info->window_left + 1) + b * 2.0f;
			float fh = static_cast<float>(info->window_bottom - info->window_top + 1) + b * 2.0f + t;
			float area = fw * fh;
			if (fw > 0.0f && fh > 0.0f && area > bestArea) {
				bestArea = area;
				bestToken = info->server_token;
				bestFrame.Set(fx, fy, fx + fw - 1.0f, fy + fh - 1.0f);
			}
		}
		free(info);
	}
	free(tokens);

	if (bestToken < 0)
		return false;
	if (outToken != nullptr)
		*outToken = bestToken;
	if (outFrame != nullptr)
		*outFrame = bestFrame;
	return true;
}

static bool
query_deskbar_frame_bounded(BRect* outFrame)
{
	if (outFrame == nullptr)
		return false;

	// Use a bounded 250ms IPC timeout rather than BDeskbar::Frame()'s
	// B_INFINITE_TIMEOUT so a slow, starting, or unresponsive Deskbar can
	// never deadlock Mission Control startup.
	BMessenger deskbar("application/x-vnd.Be-TSKB");
	if (deskbar.IsValid()) {
		BMessage request(B_GET_PROPERTY);
		request.AddSpecifier("Frame");
		request.AddSpecifier("Window", static_cast<int32>(0));
		BMessage reply;
		BRect df;
		if (deskbar.SendMessage(&request, &reply, 250000, 250000) == B_OK
			&& reply.FindRect("result", &df) == B_OK
			&& df.IsValid() && df.Width() > 0.0f && df.Height() > 0.0f) {
			*outFrame = df;
			return true;
		}
	}

	return find_visible_deskbar_window(current_workspace(), nullptr, outFrame);
}

int32_t
renku_mc_query_desktop_metrics(McDesktopMetrics* out)
{
	if (out == nullptr)
		return -1;
	ScopedBApp app("application/x-vnd.RenkuOS-MissionControl-CLI");

	std::memset(out, 0, sizeof(*out));
	BScreen screen(B_MAIN_SCREEN_ID);
	BRect sf = screen.Frame();
	out->screen_w = sf.Width() + 1.0f;
	out->screen_h = sf.Height() + 1.0f;
	rgb_color bg = screen.DesktopColor();
	out->desktop_bg_r = bg.red;
	out->desktop_bg_g = bg.green;
	out->desktop_bg_b = bg.blue;

	BRect df;
	if (query_deskbar_frame_bounded(&df)
		&& df.IsValid() && df.Width() > 0.0f && df.Height() > 0.0f) {
		out->has_deskbar = 1;
		out->deskbar_x = df.left;
		out->deskbar_y = df.top;
		out->deskbar_w = df.Width() + 1.0f;
		out->deskbar_h = df.Height() + 1.0f;
	}
	return 0;
}

int32_t
renku_mc_workspace_layout(int32_t* out_cols, int32_t* out_rows, int32_t* out_current)
{
	ScopedBApp app("application/x-vnd.RenkuOS-MissionControl-CLI");
	uint32 cols = 1;
	uint32 rows = 1;
	BPrivate::get_workspaces_layout(&cols, &rows);
	if (cols < 1 || cols > 32)
		cols = 1;
	if (rows < 1 || rows > 32)
		rows = 1;
	if (cols * rows > 32)
		rows = 32 / cols;
	if (out_cols != nullptr)
		*out_cols = static_cast<int32_t>(cols);
	if (out_rows != nullptr)
		*out_rows = static_cast<int32_t>(rows);
	if (out_current != nullptr)
		*out_current = current_workspace();
	return 0;
}

int32_t
renku_mc_sync_workspace_mode(int32_t from_ws, int32_t to_ws)
{
	if (from_ws < 0 || from_ws >= 32 || to_ws < 0 || to_ws >= 32 || from_ws == to_ws)
		return 0;
	BScreen screen(B_MAIN_SCREEN_ID);
	if (!screen.IsValid())
		return -1;
	display_mode curMode = {};
	display_mode dstMode = {};
	if (screen.GetMode(static_cast<uint32>(from_ws), &curMode) != B_OK)
		return -2;
	if (curMode.virtual_width == 0 || curMode.virtual_height == 0)
		return -3;
	bool needsSync = true;
	if (screen.GetMode(static_cast<uint32>(to_ws), &dstMode) == B_OK) {
		needsSync = (dstMode.virtual_width != curMode.virtual_width
			|| dstMode.virtual_height != curMode.virtual_height
			|| dstMode.space != curMode.space);
	}
	if (needsSync) {
		if (screen.SetMode(static_cast<uint32>(to_ws), &curMode, true) != B_OK)
			return -4;
	}
	return 0;
}

int32_t
renku_mc_activate_workspace(int32_t index)
{
	if (index < 0 || index >= 32)
		return -1;
	activate_workspace(index);
	return 0;
}

int32_t
renku_mc_set_workspace_layout(int32_t cols, int32_t rows)
{
	if (cols < 1 || rows < 1 || cols > 32 || rows > 32 || cols * rows > 32)
		return -1;
	int32 curWs = current_workspace();
	BPrivate::set_workspaces_layout(static_cast<uint32>(cols),
		static_cast<uint32>(rows));
	int32 total = cols * rows;
	for (int32 ws = 0; ws < total; ++ws) {
		if (ws != curWs)
			renku_mc_sync_workspace_mode(curWs, ws);
	}
	return 0;
}

int32_t
renku_mc_keep_previews(uint8_t keep)
{
	if (be_app == nullptr)
		return 0;
	return BPrivate::keep_window_previews(keep != 0) == B_OK ? 0 : -1;
}

int32_t
renku_mc_list_windows(int32_t workspace, McWindowInfo* out, int32_t max_count)
{
	if (out == nullptr || max_count <= 0)
		return 0;

	thread_info ti;
	team_id selfTeam = -1;
	if (get_thread_info(find_thread(nullptr), &ti) == B_OK)
		selfTeam = ti.team;

	int32* tokens = nullptr;
	int32 tokenCount = 0;
	if (BPrivate::get_window_order(workspace, &tokens, &tokenCount) != B_OK
		|| tokens == nullptr || tokenCount <= 0) {
		free(tokens);
		return 0;
	}

	int32_t written = 0;
	bool sawFrontVisible = false;
	for (int32 i = 0; i < tokenCount && written < max_count; i++) {
		client_window_info* info = get_window_info(tokens[i]);
		if (info == nullptr)
			continue;

		char appName[128];
		if (!is_candidate_window(info, selfTeam, appName, sizeof(appName))) {
			free(info);
			continue;
		}

		// Filter out windows strictly not on requested workspace when workspace >= 0
		if (workspace >= 0 && workspace < 32) {
			uint32 mask = 1u << static_cast<uint32>(workspace);
			if ((info->workspaces & mask) == 0) {
				free(info);
				continue;
			}
		}

		McWindowInfo& dst = out[written];
		std::memset(&dst, 0, sizeof(dst));
		dst.token = info->server_token;
		dst.team = info->team;
		dst.workspaces = info->workspaces;

		float border = info->border_size > 0.0f ? info->border_size : 0.0f;
		float tab = info->tab_height > 0.0f ? info->tab_height : 0.0f;
		dst.frame_x = static_cast<float>(info->window_left) - border;
		dst.frame_y = static_cast<float>(info->window_top) - border - tab;
		dst.frame_w = static_cast<float>(info->window_right - info->window_left + 1)
			+ border * 2.0f;
		dst.frame_h = static_cast<float>(info->window_bottom - info->window_top + 1)
			+ border * 2.0f + tab;
		dst.is_minimized = info->is_mini ? 1 : 0;
		dst.is_active = (!sawFrontVisible && !info->is_mini) ? 1 : 0;
		if (!info->is_mini)
			sawFrontVisible = true;

		strlcpy(dst.title, info->name, sizeof(dst.title));
		strlcpy(dst.app_name, appName, sizeof(dst.app_name));

		free(info);
		written++;
	}

	free(tokens);
	return written;
}

static int32_t
capture_window_preview_into(BBitmap& bitmap, int32_t token, int32_t max_w,
	int32_t max_h, uint8_t* out_bgra, int32_t out_cap, int32_t* out_w,
	int32_t* out_h)
{
	if (bitmap.InitCheck() != B_OK || bitmap.Bits() == nullptr)
		return -2;

	// Clear to fully transparent so the area beside Haiku's title tab is clean.
	std::memset(bitmap.Bits(), 0, bitmap.BitsLength());

	BRect used;
	status_t st = BPrivate::get_window_preview(token, &bitmap,
		BPrivate::WINDOW_PREVIEW_FIT | BPrivate::WINDOW_PREVIEW_DECORATOR, &used);
	if (st != B_OK || !used.IsValid())
		return -3;

	int32 uw = static_cast<int32>(std::ceil(used.right)) + 1;
	int32 uh = static_cast<int32>(std::ceil(used.bottom)) + 1;
	if (uw < 1)
		uw = 1;
	if (uh < 1)
		uh = 1;
	if (uw > max_w)
		uw = max_w;
	if (uh > max_h)
		uh = max_h;

	int64_t needed = static_cast<int64_t>(uw) * static_cast<int64_t>(uh) * 4;
	if (needed > out_cap)
		return -4;

	const uint8_t* src = static_cast<const uint8_t*>(bitmap.Bits());
	int32 bpr = bitmap.BytesPerRow();
	for (int32 y = 0; y < uh; y++) {
		std::memcpy(out_bgra + static_cast<size_t>(y) * uw * 4,
			src + static_cast<size_t>(y) * bpr,
			static_cast<size_t>(uw) * 4);
	}

	*out_w = uw;
	*out_h = uh;
	return 0;
}

struct McPreviewSession {
	BBitmap* bitmap;
	int32_t max_w;
	int32_t max_h;
};

void*
renku_mc_preview_session_create(int32_t max_w, int32_t max_h)
{
	if (max_w < 16 || max_h < 16)
		return nullptr;
	if (max_w > 1280)
		max_w = 1280;
	if (max_h > 960)
		max_h = 960;

	BBitmap* bmp = new (std::nothrow) BBitmap(
		BRect(0, 0, static_cast<float>(max_w - 1),
			static_cast<float>(max_h - 1)),
		B_RGBA32);
	if (bmp == nullptr || bmp->InitCheck() != B_OK || bmp->Bits() == nullptr) {
		delete bmp;
		return nullptr;
	}
	McPreviewSession* session = new (std::nothrow) McPreviewSession();
	if (session == nullptr) {
		delete bmp;
		return nullptr;
	}
	session->bitmap = bmp;
	session->max_w = max_w;
	session->max_h = max_h;
	return session;
}

int32_t
renku_mc_preview_session_capture(void* raw_session, int32_t token,
	uint8_t* out_bgra, int32_t out_cap, int32_t* out_w, int32_t* out_h)
{
	McPreviewSession* session = static_cast<McPreviewSession*>(raw_session);
	if (session == nullptr || session->bitmap == nullptr
		|| out_bgra == nullptr || out_w == nullptr || out_h == nullptr
		|| out_cap <= 0) {
		return -1;
	}
	return capture_window_preview_into(*session->bitmap, token,
		session->max_w, session->max_h, out_bgra, out_cap, out_w, out_h);
}

void
renku_mc_preview_session_destroy(void* raw_session)
{
	McPreviewSession* session = static_cast<McPreviewSession*>(raw_session);
	if (session == nullptr)
		return;
	if (be_app != nullptr)
		delete session->bitmap;
	delete session;
}

int32_t
renku_mc_capture_window_preview(int32_t token, int32_t max_w, int32_t max_h,
	uint8_t* out_bgra, int32_t out_cap, int32_t* out_w, int32_t* out_h)
{
	if (out_bgra == nullptr || out_w == nullptr || out_h == nullptr
		|| max_w < 16 || max_h < 16 || out_cap <= 0) {
		return -1;
	}
	if (max_w > 1280)
		max_w = 1280;
	if (max_h > 960)
		max_h = 960;

	BBitmap bitmap(BRect(0, 0, static_cast<float>(max_w - 1),
		static_cast<float>(max_h - 1)), B_RGBA32);
	return capture_window_preview_into(bitmap, token, max_w, max_h,
		out_bgra, out_cap, out_w, out_h);
}

int32_t
renku_mc_load_team_icon_bgra(int32_t team, int32_t dim, uint8_t* out_bgra,
	int32_t out_cap)
{
	if (team <= 0 || dim < 8 || dim > 128 || out_bgra == nullptr
		|| out_cap < dim * dim * 4 || be_roster == nullptr) {
		return -1;
	}

	app_info info;
	if (be_roster->GetRunningAppInfo(team, &info) != B_OK)
		return -2;

	BBitmap icon(BRect(0, 0, static_cast<float>(dim - 1),
		static_cast<float>(dim - 1)), B_RGBA32);
	if (icon.InitCheck() != B_OK || icon.Bits() == nullptr)
		return -3;

	std::memset(icon.Bits(), 0, icon.BitsLength());
	if (BNodeInfo::GetTrackerIcon(&info.ref, &icon, static_cast<icon_size>(dim)) != B_OK)
		return -4;

	const uint8_t* src = static_cast<const uint8_t*>(icon.Bits());
	int32 bpr = icon.BytesPerRow();
	for (int32 y = 0; y < dim; y++) {
		std::memcpy(out_bgra + static_cast<size_t>(y) * dim * 4,
			src + static_cast<size_t>(y) * bpr,
			static_cast<size_t>(dim) * 4);
	}
	return 0;
}

int32_t
renku_mc_focus_window(int32_t token, int32_t workspace)
{
	if (workspace >= 0 && workspace < 32 && workspace != current_workspace())
		activate_workspace(workspace);
	do_window_action(token, B_BRING_TO_FRONT, BRect(), false);
	return 0;
}

int32_t
renku_mc_move_window_to_workspace(int32_t token, int32_t workspace)
{
	if (workspace < 0 || workspace >= 32)
		return -1;
	SetWindowWorkspacesFn fn = resolve_set_window_workspaces();
	if (fn == nullptr)
		return -2;
	return fn(token, 1u << static_cast<uint32>(workspace)) == B_OK ? 0 : -3;
}

int32_t
renku_mc_snap_active_window(float left, float top, float right, float bottom)
{
	ScopedBApp app("application/x-vnd.RenkuOS-MissionControl-CLI");
	SnapWindowFn snapFn = resolve_snap_window();
	if (snapFn == nullptr)
		return -2;

	thread_info ti;
	team_id selfTeam = -1;
	if (get_thread_info(find_thread(nullptr), &ti) == B_OK)
		selfTeam = ti.team;

	int32 ws = current_workspace();
	int32* tokens = nullptr;
	int32 count = 0;
	if (BPrivate::get_window_order(ws, &tokens, &count) != B_OK
		|| tokens == nullptr || count <= 0) {
		free(tokens);
		return -3;
	}

	int32 targetToken = -1;
	uint32 mask = (ws >= 0 && ws < 32) ? (1u << static_cast<uint32>(ws)) : 0xFFFFFFFFu;
	for (int32 i = 0; i < count; i++) {
		client_window_info* info = get_window_info(tokens[i]);
		if (info == nullptr)
			continue;
		char appName[128];
		bool ok = is_candidate_window(info, selfTeam, appName, sizeof(appName))
			&& !info->is_mini
			&& (info->workspaces & mask) != 0
			&& (info->flags & (B_NOT_MOVABLE | B_NOT_RESIZABLE)) == 0;
		int32 tok = info->server_token;
		free(info);
		if (ok) {
			targetToken = tok;
			break;
		}
	}
	free(tokens);

	if (targetToken < 0)
		return -4;

	return snapFn(targetToken, BRect(left, top, right, bottom)) == B_OK ? 0 : -5;
}

int32_t
renku_mc_install_global_shortcut(const char* settings_path,
	const char* command_display, const char* const* argv, int32_t argc,
	const char* match_substr, uint32_t key_code, uint32_t required_mods,
	uint32_t forbidden_mods)
{
	if (settings_path == nullptr || command_display == nullptr
		|| command_display[0] == '\0' || argv == nullptr || argc <= 0
		|| match_substr == nullptr || match_substr[0] == '\0') {
		return -1;
	}

	BMessage existing;
	{
		BFile readFile(settings_path, B_READ_ONLY);
		if (readFile.InitCheck() == B_OK)
			existing.Unflatten(&readFile);
	}

	BMessage updated;
	int32 idx = 0;
	BMessage spec;
	while (existing.FindMessage("spec", idx++, &spec) == B_OK) {
		const char* cmd = nullptr;
		if (spec.FindString("command", &cmd) == B_OK && cmd != nullptr
			&& std::strstr(cmd, match_substr) != nullptr) {
			continue;
		}
		updated.AddMessage("spec", &spec);
	}

	BMessage newSpec;
	newSpec.AddString("class", "ShortcutsSpec");
	newSpec.AddString("command", command_display);
	newSpec.AddInt32("key", static_cast<int32>(key_code));

	newSpec.AddInt32("mcidx", (required_mods & B_SHIFT_KEY) ? 1 : 0);
	newSpec.AddInt32("mcidx", (required_mods & B_CONTROL_KEY) ? 1 : 0);
	newSpec.AddInt32("mcidx", (required_mods & B_COMMAND_KEY) ? 1 : 0);
	newSpec.AddInt32("mcidx", (required_mods & B_OPTION_KEY) ? 1 : 0);

	BMessage tester;
	tester.AddString("class", "HasBitsFieldTester");
	tester.AddInt32("rqBits", static_cast<int32>(required_mods));
	tester.AddInt32("fbBits", static_cast<int32>(forbidden_mods));
	newSpec.AddMessage("modtester", &tester);

	BMessage actuator;
	actuator.AddString("class", "LaunchCommandActuator");
	for (int32_t i = 0; i < argc; i++) {
		if (argv[i] != nullptr)
			actuator.AddString("largv", argv[i]);
	}
	newSpec.AddMessage("act", &actuator);

	updated.AddMessage("spec", &newSpec);

	BString tmpPath(settings_path);
	tmpPath << ".tmp." << static_cast<int>(getpid());
	{
		BFile writeFile(tmpPath.String(),
			B_WRITE_ONLY | B_CREATE_FILE | B_ERASE_FILE);
		if (writeFile.InitCheck() != B_OK)
			return -2;
		if (updated.Flatten(&writeFile) != B_OK) {
			unlink(tmpPath.String());
			return -3;
		}
	}
	if (rename(tmpPath.String(), settings_path) != 0) {
		unlink(tmpPath.String());
		return -4;
	}
	return 0;
}

int32_t
renku_mc_install_ipc_filter(void)
{
	if (be_app == nullptr)
		return -1;
	std::lock_guard<std::mutex> lock(gIpcMutex);
	if (gIpcFilterInstalled)
		return 0;
	if (be_app->Lock()) {
		be_app->AddCommonFilter(new MissionControlIpcFilter());
		be_app->Unlock();
		gIpcFilterInstalled = true;
		return 0;
	}
	return -2;
}

int32_t
renku_mc_poll_workspace_switch(int32_t* out_dx, int32_t* out_dy)
{
	if (out_dx == nullptr || out_dy == nullptr)
		return 0;
	std::lock_guard<std::mutex> lock(gIpcMutex);
	if (gPendingSwitches.empty())
		return 0;
	auto item = gPendingSwitches.front();
	gPendingSwitches.pop_front();
	*out_dx = item.first;
	*out_dy = item.second;
	return 1;
}

int32_t
renku_mc_poll_dismiss(void)
{
	return gPendingDismiss.exchange(false, std::memory_order_acq_rel) ? 1 : 0;
}

int32_t
renku_mc_is_team_mission_control(int32_t team)
{
	if (team <= 10 || be_roster == nullptr)
		return 0;
	app_info info;
	if (be_roster->GetRunningAppInfo(static_cast<team_id>(team), &info) != B_OK)
		return 0;
	return std::strcmp(info.signature, "application/x-vnd.RenkuOS-MissionControl") == 0 ? 1 : 0;
}

int32_t
renku_mc_send_dismiss_to_running(void)
{
	// Do NOT construct a temporary ScopedBApp here: if dismissal fails and
	// main() falls through to RenkuPlatform::new(), Haiku forbids creating a
	// second BApplication in the same process. be_roster + fire-and-forget
	// BMessenger::SendMessage work without a BApplication.
	if (be_roster == nullptr)
		return 0;

	thread_info ti;
	team_id selfTeam = -1;
	if (get_thread_info(find_thread(nullptr), &ti) == B_OK)
		selfTeam = ti.team;

	BList teams;
	be_roster->GetAppList("application/x-vnd.RenkuOS-MissionControl", &teams);
	for (int32 i = 0; i < teams.CountItems(); i++) {
		team_id targetTeam = static_cast<team_id>(
			reinterpret_cast<intptr_t>(teams.ItemAt(i)));
		if (targetTeam <= 0 || targetTeam == selfTeam)
			continue;
		BMessenger target(nullptr, targetTeam);
		if (!target.IsValid())
			continue;
		BMessage msg(kMsgToggleDismiss);
		if (target.SendMessage(&msg, static_cast<BHandler*>(nullptr), 250000) == B_OK)
			return 1;
	}
	return 0;
}

int32_t
renku_mc_send_workspace_switch_to_running(int32_t dx, int32_t dy)
{
	// Do NOT construct a temporary ScopedBApp here: if no running Exposé is
	// found, run_native_workspace_slide() constructs the single process BApplication.
	if (be_roster == nullptr)
		return 0;

	thread_info ti;
	team_id selfTeam = -1;
	if (get_thread_info(find_thread(nullptr), &ti) == B_OK)
		selfTeam = ti.team;

	BList teams;
	be_roster->GetAppList("application/x-vnd.RenkuOS-MissionControl", &teams);
	for (int32 i = 0; i < teams.CountItems(); i++) {
		team_id targetTeam = static_cast<team_id>(
			reinterpret_cast<intptr_t>(teams.ItemAt(i)));
		if (targetTeam <= 0 || targetTeam == selfTeam)
			continue;
		BMessenger target(nullptr, targetTeam);
		if (!target.IsValid())
			continue;
		BMessage msg(kMsgSwitchWorkspace);
		msg.AddInt32("dx", dx);
		msg.AddInt32("dy", dy);
		if (target.SendMessage(&msg, static_cast<BHandler*>(nullptr), 250000) == B_OK)
			return 1;
	}
	return 0;
}

int32_t
renku_mc_has_native_workspace_transition(void)
{
	return resolve_bounce_workspace_edge() != nullptr ? 1 : 0;
}

int32_t
renku_mc_bounce_workspace_edge(int32_t dx, int32_t dy)
{
	ScopedBApp app("application/x-vnd.RenkuOS-MissionControl-CLI");
	BounceWorkspaceEdgeFn fn = resolve_bounce_workspace_edge();
	if (fn == nullptr)
		return -1;
	return fn(dx, dy) == B_OK ? 0 : -2;
}

int32_t
renku_mc_capture_screen_scaled(int32_t max_w, int32_t max_h, uint8_t* out_bgra,
	int32_t out_cap, int32_t* out_w, int32_t* out_h)
{
	if (out_bgra == nullptr || out_w == nullptr || out_h == nullptr
		|| max_w < 64 || max_h < 64 || out_cap <= 0) {
		return -1;
	}
	if (max_w > 1920)
		max_w = 1920;
	if (max_h > 1200)
		max_h = 1200;

	ScopedBApp app("application/x-vnd.RenkuOS-MissionControl-CLI");
	BScreen screen(B_MAIN_SCREEN_ID);
	BBitmap* bmp = nullptr;
	if (!screen.IsValid() || screen.GetBitmap(&bmp, false) != B_OK || bmp == nullptr) {
		delete bmp;
		return -2;
	}

	int32 sw = bmp->Bounds().IntegerWidth() + 1;
	int32 sh = bmp->Bounds().IntegerHeight() + 1;
	if (sw <= 0 || sh <= 0 || bmp->Bits() == nullptr
		|| (bmp->ColorSpace() != B_RGB32 && bmp->ColorSpace() != B_RGBA32)) {
		delete bmp;
		return -3;
	}

	int32 dw = sw;
	int32 dh = sh;
	if (dw > max_w || dh > max_h) {
		if (static_cast<int64_t>(max_w) * sh > static_cast<int64_t>(max_h) * sw) {
			dh = max_h;
			dw = std::max<int32>(1, static_cast<int32>((static_cast<int64_t>(dh) * sw) / sh));
		} else {
			dw = max_w;
			dh = std::max<int32>(1, static_cast<int32>((static_cast<int64_t>(dw) * sh) / sw));
		}
	}

	int64_t needed = static_cast<int64_t>(dw) * static_cast<int64_t>(dh) * 4;
	if (needed > out_cap) {
		delete bmp;
		return -4;
	}

	const uint8_t* src = static_cast<const uint8_t*>(bmp->Bits());
	int32 sbpr = bmp->BytesPerRow();
	if (dw == sw && dh == sh) {
		for (int32 y = 0; y < dh; y++) {
			const uint8_t* srow = src + y * sbpr;
			uint8_t* drow = out_bgra + static_cast<size_t>(y) * dw * 4;
			std::memcpy(drow, srow, static_cast<size_t>(dw) * 4);
			for (int32 x = 0; x < dw; x++)
				drow[x * 4 + 3] = 255;
		}
	} else {
		// Fast 2x2 bilinear sample downscale for crisp text & zero stair-stepping.
		for (int32 y = 0; y < dh; y++) {
			float fy = (static_cast<float>(y) + 0.5f) * static_cast<float>(sh)
				/ static_cast<float>(dh) - 0.5f;
			int32 y0 = std::clamp<int32>(static_cast<int32>(std::floor(fy)), 0, sh - 1);
			int32 y1 = std::min<int32>(y0 + 1, sh - 1);
			uint32_t wy = static_cast<uint32_t>(std::clamp(fy - y0, 0.0f, 1.0f) * 256.0f);
			uint32_t iwy = 256 - wy;
			const uint8_t* r0 = src + y0 * sbpr;
			const uint8_t* r1 = src + y1 * sbpr;
			uint8_t* drow = out_bgra + static_cast<size_t>(y) * dw * 4;
			for (int32 x = 0; x < dw; x++) {
				float fx = (static_cast<float>(x) + 0.5f) * static_cast<float>(sw)
					/ static_cast<float>(dw) - 0.5f;
				int32 x0 = std::clamp<int32>(static_cast<int32>(std::floor(fx)), 0, sw - 1);
				int32 x1 = std::min<int32>(x0 + 1, sw - 1);
				uint32_t wx = static_cast<uint32_t>(std::clamp(fx - x0, 0.0f, 1.0f) * 256.0f);
				uint32_t iwx = 256 - wx;
				const uint8_t* p00 = r0 + x0 * 4;
				const uint8_t* p10 = r0 + x1 * 4;
				const uint8_t* p01 = r1 + x0 * 4;
				const uint8_t* p11 = r1 + x1 * 4;
				for (int c = 0; c < 3; c++) {
					uint32_t top = p00[c] * iwx + p10[c] * wx;
					uint32_t bot = p01[c] * iwx + p11[c] * wx;
					drow[x * 4 + c] = static_cast<uint8_t>((top * iwy + bot * wy + 32768) >> 16);
				}
				drow[x * 4 + 3] = 255;
			}
		}
	}

	delete bmp;
	*out_w = dw;
	*out_h = dh;
	return 0;
}

int32_t
renku_mc_capture_special_window(int32_t kind, int32_t max_w, int32_t max_h,
	uint8_t* out_bgra, int32_t out_cap, int32_t* out_w, int32_t* out_h,
	float* out_x, float* out_y, float* out_fw, float* out_fh)
{
	if (out_bgra == nullptr || out_w == nullptr || out_h == nullptr
		|| max_w < 32 || max_h < 32 || out_cap <= 0) {
		return -1;
	}
	int32 ws = current_workspace();
	int32 foundToken = -1;
	float fx = 0.0f, fy = 0.0f, fw = 0.0f, fh = 0.0f;

	if (kind == 1) {
		BRect df;
		if (!find_visible_deskbar_window(ws, &foundToken, &df))
			return -3;
		fx = df.left;
		fy = df.top;
		fw = df.Width() + 1.0f;
		fh = df.Height() + 1.0f;
	} else {
		int32* tokens = nullptr;
		int32 count = 0;
		if (BPrivate::get_window_order(ws, &tokens, &count) != B_OK
			|| tokens == nullptr || count <= 0) {
			free(tokens);
			return -2;
		}
		for (int32 i = 0; i < count; i++) {
			client_window_info* info = get_window_info(tokens[i]);
			if (info == nullptr)
				continue;
			// Tracker Desktop wallpaper window
			bool match = (info->show_hide_level == 0
				&& info->tab_height <= 0.0f && info->border_size <= 0.0f
				&& std::strcmp(info->name, "Desktop") == 0);
			if (match) {
				foundToken = info->server_token;
				float b = info->border_size > 0.0f ? info->border_size : 0.0f;
				float t = info->tab_height > 0.0f ? info->tab_height : 0.0f;
				fx = static_cast<float>(info->window_left) - b;
				fy = static_cast<float>(info->window_top) - b - t;
				fw = static_cast<float>(info->window_right - info->window_left + 1) + b * 2.0f;
				fh = static_cast<float>(info->window_bottom - info->window_top + 1) + b * 2.0f + t;
				free(info);
				break;
			}
			free(info);
		}
		free(tokens);
	}

	if (foundToken < 0)
		return -3;
	if (out_x != nullptr)
		*out_x = fx;
	if (out_y != nullptr)
		*out_y = fy;
	if (out_fw != nullptr)
		*out_fw = fw;
	if (out_fh != nullptr)
		*out_fh = fh;

	return renku_mc_capture_window_preview(foundToken, max_w, max_h, out_bgra,
		out_cap, out_w, out_h);
}

static bool
set_deskbar_target_hidden(const char* sig, bool hidden, bool* outUsedScripting)
{
	if (sig == nullptr || be_roster == nullptr || !be_roster->IsRunning(sig))
		return false;
	BMessenger target(sig);
	if (!target.IsValid())
		return false;

	// Prefer RenkuDeskbar's synchronous hide/show IPC (hides + Sync()s Window 0
	// and arms a 2.5s failsafe auto-restore watchdog).
	if (outUsedScripting == nullptr || !*outUsedScripting) {
		BMessage req(kMsgSetDeskbarSlideHidden);
		req.AddBool("hidden", hidden);
		BMessage reply;
		int32 err = B_ERROR;
		if (target.SendMessage(&req, &reply, 250000, 250000) == B_OK
			&& reply.FindInt32("error", &err) == B_OK && err == B_OK) {
			if (outUsedScripting != nullptr)
				*outUsedScripting = false;
			return true;
		}
	}

	// Fallback for legacy Haiku Deskbar via standard BWindow "Hidden" scripting.
	BMessage scriptReq(B_SET_PROPERTY);
	scriptReq.AddSpecifier("Hidden");
	scriptReq.AddSpecifier("Window", static_cast<int32>(0));
	scriptReq.AddBool("data", hidden);
	BMessage scriptReply;
	if (target.SendMessage(&scriptReq, &scriptReply, 250000, 250000) == B_OK) {
		if (outUsedScripting != nullptr)
			*outUsedScripting = true;
		return true;
	}
	return false;
}

struct ScopedDeskbarHide {
	bool hidSystem = false;
	bool hidPreview = false;
	bool systemScripting = false;
	bool previewScripting = false;

	ScopedDeskbarHide()
	{
		hidSystem = set_deskbar_target_hidden("application/x-vnd.Be-TSKB", true,
			&systemScripting);
		hidPreview = set_deskbar_target_hidden("application/x-vnd.RenkuOS-Deskbar", true,
			&previewScripting);
	}

	void Restore()
	{
		if (hidSystem) {
			set_deskbar_target_hidden("application/x-vnd.Be-TSKB", false, &systemScripting);
			hidSystem = false;
		}
		if (hidPreview) {
			set_deskbar_target_hidden("application/x-vnd.RenkuOS-Deskbar", false,
				&previewScripting);
			hidPreview = false;
		}
	}

	~ScopedDeskbarHide()
	{
		Restore();
	}
};

int32_t
renku_mc_set_deskbar_hidden(uint8_t hidden)
{
	bool s1 = false;
	bool s2 = false;
	bool ok1 = set_deskbar_target_hidden("application/x-vnd.Be-TSKB", hidden != 0, &s1);
	bool ok2 = set_deskbar_target_hidden("application/x-vnd.RenkuOS-Deskbar", hidden != 0, &s2);
	return (ok1 || ok2) ? 0 : -1;
}

namespace {

static void
blit_bitmap_rect(const BBitmap* src, int32 srcX, int32 srcY, BBitmap* dst,
	int32 dstX, int32 dstY, int32 copyW, int32 copyH)
{
	if (src == nullptr || dst == nullptr || copyW <= 0 || copyH <= 0)
		return;
	int32 sw = src->Bounds().IntegerWidth() + 1;
	int32 sh = src->Bounds().IntegerHeight() + 1;
	int32 dw = dst->Bounds().IntegerWidth() + 1;
	int32 dh = dst->Bounds().IntegerHeight() + 1;

	if (srcX < 0) { dstX -= srcX; copyW += srcX; srcX = 0; }
	if (srcY < 0) { dstY -= srcY; copyH += srcY; srcY = 0; }
	if (dstX < 0) { srcX -= dstX; copyW += dstX; dstX = 0; }
	if (dstY < 0) { srcY -= dstY; copyH += dstY; dstY = 0; }
	if (srcX + copyW > sw) copyW = sw - srcX;
	if (srcY + copyH > sh) copyH = sh - srcY;
	if (dstX + copyW > dw) copyW = dw - dstX;
	if (dstY + copyH > dh) copyH = dh - dstY;
	if (copyW <= 0 || copyH <= 0)
		return;

	const uint8_t* sbase = static_cast<const uint8_t*>(src->Bits());
	uint8_t* dbase = static_cast<uint8_t*>(dst->Bits());
	int32 sbpr = src->BytesPerRow();
	int32 dbpr = dst->BytesPerRow();
	size_t rowBytes = static_cast<size_t>(copyW) * 4;
	for (int32 y = 0; y < copyH; ++y) {
		std::memcpy(
			dbase + static_cast<size_t>(dstY + y) * dbpr + static_cast<size_t>(dstX) * 4,
			sbase + static_cast<size_t>(srcY + y) * sbpr + static_cast<size_t>(srcX) * 4,
			rowBytes);
	}
}

static void
blend_rgba_onto_rgb32(const BBitmap* src, int32 srcX, int32 srcY, BBitmap* dst,
	int32 dstX, int32 dstY, int32 copyW, int32 copyH)
{
	if (src == nullptr || dst == nullptr || copyW <= 0 || copyH <= 0)
		return;
	int32 sw = src->Bounds().IntegerWidth() + 1;
	int32 sh = src->Bounds().IntegerHeight() + 1;
	int32 dw = dst->Bounds().IntegerWidth() + 1;
	int32 dh = dst->Bounds().IntegerHeight() + 1;

	if (srcX < 0) { dstX -= srcX; copyW += srcX; srcX = 0; }
	if (srcY < 0) { dstY -= srcY; copyH += srcY; srcY = 0; }
	if (dstX < 0) { srcX -= dstX; copyW += dstX; dstX = 0; }
	if (dstY < 0) { srcY -= dstY; copyH += dstY; dstY = 0; }
	if (srcX + copyW > sw) copyW = sw - srcX;
	if (srcY + copyH > sh) copyH = sh - srcY;
	if (dstX + copyW > dw) copyW = dw - dstX;
	if (dstY + copyH > dh) copyH = dh - dstY;
	if (copyW <= 0 || copyH <= 0)
		return;

	const uint8_t* sbase = static_cast<const uint8_t*>(src->Bits());
	uint8_t* dbase = static_cast<uint8_t*>(dst->Bits());
	int32 sbpr = src->BytesPerRow();
	int32 dbpr = dst->BytesPerRow();
	for (int32 y = 0; y < copyH; ++y) {
		const uint8_t* sp = sbase + static_cast<size_t>(srcY + y) * sbpr
			+ static_cast<size_t>(srcX) * 4;
		uint8_t* dp = dbase + static_cast<size_t>(dstY + y) * dbpr
			+ static_cast<size_t>(dstX) * 4;
		for (int32 x = 0; x < copyW; ++x) {
			uint32_t a = sp[3];
			if (a == 255) {
				dp[0] = sp[0];
				dp[1] = sp[1];
				dp[2] = sp[2];
				dp[3] = 255;
			} else if (a > 0) {
				uint32_t inv = 255 - a;
				dp[0] = static_cast<uint8_t>((sp[0] * a + dp[0] * inv + 127) / 255);
				dp[1] = static_cast<uint8_t>((sp[1] * a + dp[1] * inv + 127) / 255);
				dp[2] = static_cast<uint8_t>((sp[2] * a + dp[2] * inv + 127) / 255);
				dp[3] = 255;
			}
			sp += 4;
			dp += 4;
		}
	}
}

static void
fill_bitmap_rect(BBitmap* dst, int32 x, int32 y, int32 w, int32 h, uint32_t bgraPixel)
{
	if (dst == nullptr || w <= 0 || h <= 0)
		return;
	int32 dw = dst->Bounds().IntegerWidth() + 1;
	int32 dh = dst->Bounds().IntegerHeight() + 1;
	if (x < 0) { w += x; x = 0; }
	if (y < 0) { h += y; y = 0; }
	if (x + w > dw) w = dw - x;
	if (y + h > dh) h = dh - y;
	if (w <= 0 || h <= 0)
		return;

	uint8_t* dbase = static_cast<uint8_t*>(dst->Bits());
	int32 dbpr = dst->BytesPerRow();
	for (int32 row = 0; row < h; ++row) {
		uint32_t* p = reinterpret_cast<uint32_t*>(
			dbase + static_cast<size_t>(y + row) * dbpr + static_cast<size_t>(x) * 4);
		for (int32 col = 0; col < w; ++col)
			p[col] = bgraPixel;
	}
}

static void
draw_space_indicator_pill(BView* view, int32 sw, int32 sh, const char* label,
	int32 activeWs, int32 totalWs, bool isDark, float alpha)
{
	if (view == nullptr || alpha <= 0.02f)
		return;
	int32 dotsCount = std::clamp<int32>(totalWs, 1, 12);
	BFont font(be_plain_font);
	font.SetSize(13.5f);
	view->SetFont(&font);

	const char* text = (label != nullptr && label[0] != '\0') ? label : "Workspace";
	float textW = view->StringWidth(text);
	font_height fh;
	font.GetHeight(&fh);

	float dotsW = static_cast<float>(dotsCount - 1) * (7.0f + 6.0f) + 20.0f;
	float pillW = std::ceil(16.0f + textW + 12.0f + dotsW + 16.0f);
	float pillH = 34.0f;
	float pillX = std::floor((static_cast<float>(sw) - pillW) * 0.5f);
	float pillY = static_cast<float>(sh) - 28.0f - pillH;
	BRect pillRect(pillX, pillY, pillX + pillW - 1.0f, pillY + pillH - 1.0f);

	auto scaleAlpha = [alpha](uint8 baseA) -> uint8 {
		return static_cast<uint8>(std::clamp(std::round(baseA * alpha), 0.0f, 255.0f));
	};

	view->PushState();
	view->SetDrawingMode(B_OP_ALPHA);
	view->SetBlendingMode(B_PIXEL_ALPHA, B_ALPHA_OVERLAY);

	rgb_color bg = isDark
		? rgb_color{0x16, 0x1B, 0x24, scaleAlpha(220)}
		: rgb_color{0xF0, 0xF4, 0xF8, scaleAlpha(232)};
	rgb_color border = isDark
		? rgb_color{0xFF, 0xFF, 0xFF, scaleAlpha(44)}
		: rgb_color{0x16, 0x24, 0x36, scaleAlpha(56)};
	rgb_color fg = isDark
		? rgb_color{0xF4, 0xF7, 0xFB, scaleAlpha(255)}
		: rgb_color{0x16, 0x20, 0x2C, scaleAlpha(255)};
	rgb_color gold{0xFF, 0xCB, 0x00, scaleAlpha(255)};
	rgb_color idleDot = isDark
		? rgb_color{0xFF, 0xFF, 0xFF, scaleAlpha(78)}
		: rgb_color{0x16, 0x24, 0x36, scaleAlpha(74)};

	view->SetHighColor(bg);
	view->FillRoundRect(pillRect, 11.0f, 11.0f);
	view->SetHighColor(border);
	view->StrokeRoundRect(pillRect, 11.0f, 11.0f);

	float baselineY = pillY + (pillH + fh.ascent - fh.descent) * 0.5f;
	view->SetHighColor(fg);
	view->DrawString(text, BPoint(pillX + 16.0f, baselineY));

	float dotX = pillX + 16.0f + textW + 12.0f;
	float dotY = pillY + (pillH - 7.0f) * 0.5f;
	for (int32 i = 0; i < dotsCount; ++i) {
		bool active = (i == activeWs);
		float dw = active ? 20.0f : 7.0f;
		view->SetHighColor(active ? gold : idleDot);
		view->FillRoundRect(BRect(dotX, dotY, dotX + dw - 1.0f, dotY + 6.0f), 3.5f, 3.5f);
		dotX += dw + 6.0f;
	}
	view->PopState();
}

static BBitmap*
compose_workspace_bitmap_no_deskbar(int32 ws, int32 sw, int32 sh)
{
	BBitmap* bmp = new (std::nothrow) BBitmap(
		BRect(0, 0, static_cast<float>(sw - 1), static_cast<float>(sh - 1)),
		B_RGB32);
	if (bmp == nullptr || bmp->InitCheck() != B_OK || bmp->Bits() == nullptr) {
		delete bmp;
		return nullptr;
	}

	BScreen screen(B_MAIN_SCREEN_ID);
	rgb_color bg = screen.DesktopColor();
	uint32_t bgPx = (0xFFu << 24)
		| (static_cast<uint32_t>(bg.red) << 16)
		| (static_cast<uint32_t>(bg.green) << 8)
		| static_cast<uint32_t>(bg.blue);
	fill_bitmap_rect(bmp, 0, 0, sw, sh, bgPx);

	// 1. Capture Tracker's "Desktop" wallpaper/icon layer at native 1:1 resolution
	int32* tokens = nullptr;
	int32 tokenCount = 0;
	int32 desktopToken = -1;
	if (BPrivate::get_window_order(ws, &tokens, &tokenCount) == B_OK
		&& tokens != nullptr && tokenCount > 0) {
		for (int32 i = 0; i < tokenCount; ++i) {
			client_window_info* info = get_window_info(tokens[i]);
			if (info == nullptr)
				continue;
			bool isDesktop = (info->show_hide_level == 0
				&& info->tab_height <= 0.0f && info->border_size <= 0.0f
				&& std::strcmp(info->name, "Desktop") == 0);
			int32 tok = info->server_token;
			free(info);
			if (isDesktop) {
				desktopToken = tok;
				break;
			}
		}
		free(tokens);
	}
	if (desktopToken >= 0) {
		BBitmap deskBmp(BRect(0, 0, static_cast<float>(sw - 1), static_cast<float>(sh - 1)),
			B_RGBA32);
		if (deskBmp.InitCheck() == B_OK && deskBmp.Bits() != nullptr) {
			std::memset(deskBmp.Bits(), 0, deskBmp.BitsLength());
			BRect used;
			if (BPrivate::get_window_preview(desktopToken, &deskBmp,
					BPrivate::WINDOW_PREVIEW_FIT, &used) == B_OK && used.IsValid()) {
				int32 uw = std::min<int32>(sw, static_cast<int32>(std::ceil(used.right)) + 1);
				int32 uh = std::min<int32>(sh, static_cast<int32>(std::ceil(used.bottom)) + 1);
				blend_rgba_onto_rgb32(&deskBmp, 0, 0, bmp, 0, 0, uw, uh);
			}
		}
	}

	// 2. Composite all visible normal windows on target workspace back-to-front at 1:1
	//    (Deskbar is explicitly excluded by is_candidate_window -> NEVER shown during slide!)
	McWindowInfo wins[64];
	int32 count = renku_mc_list_windows(ws, wins, 64);
	for (int32 i = count - 1; i >= 0; --i) {
		const McWindowInfo& w = wins[i];
		if (w.is_minimized != 0)
			continue;
		int32 ww = std::clamp<int32>(static_cast<int32>(std::ceil(w.frame_w)), 16, sw);
		int32 wh = std::clamp<int32>(static_cast<int32>(std::ceil(w.frame_h)), 16, sh);
		BBitmap winBmp(BRect(0, 0, static_cast<float>(ww - 1), static_cast<float>(wh - 1)),
			B_RGBA32);
		if (winBmp.InitCheck() != B_OK || winBmp.Bits() == nullptr)
			continue;
		std::memset(winBmp.Bits(), 0, winBmp.BitsLength());
		BRect used;
		if (BPrivate::get_window_preview(w.token, &winBmp,
				BPrivate::WINDOW_PREVIEW_FIT | BPrivate::WINDOW_PREVIEW_DECORATOR,
				&used) == B_OK && used.IsValid()) {
			int32 uw = std::min<int32>(ww, static_cast<int32>(std::ceil(used.right)) + 1);
			int32 uh = std::min<int32>(wh, static_cast<int32>(std::ceil(used.bottom)) + 1);
			blend_rgba_onto_rgb32(&winBmp, 0, 0, bmp,
				static_cast<int32>(std::round(w.frame_x)),
				static_cast<int32>(std::round(w.frame_y)), uw, uh);
		}
	}
	return bmp;
}

class NativeSlideView : public BView {
public:
	NativeSlideView(BRect frame, BBitmap* backBmp, BLocker* backLock, sem_id firstDrawSem)
		:
		BView(frame, "renku_slide_view", B_FOLLOW_ALL, B_WILL_DRAW),
		fBackBmp(backBmp),
		fBackLock(backLock),
		fFirstDrawSem(firstDrawSem),
		fSignaledFirstDraw(false)
	{
		SetViewColor(B_TRANSPARENT_COLOR);
	}

	void Draw(BRect updateRect) override
	{
		if (fBackLock != nullptr && fBackLock->Lock()) {
			if (fBackBmp != nullptr)
				DrawBitmap(fBackBmp, updateRect, updateRect);
			fBackLock->Unlock();
		}
		if (!fSignaledFirstDraw && fFirstDrawSem >= B_OK) {
			fSignaledFirstDraw = true;
			Sync();
			release_sem(fFirstDrawSem);
		}
	}

private:
	BBitmap* fBackBmp;
	BLocker* fBackLock;
	sem_id fFirstDrawSem;
	bool fSignaledFirstDraw;
};

class NativeSlideWindow : public BWindow {
public:
	NativeSlideWindow(BRect frame, BBitmap* backBmp, BLocker* backLock, sem_id firstDrawSem)
		:
		BWindow(frame, "RenkuWorkspaceSlide", B_NO_BORDER_WINDOW_LOOK,
			B_FLOATING_ALL_WINDOW_FEEL,
			B_NOT_MOVABLE | B_NOT_RESIZABLE | B_AVOID_FOCUS | B_WILL_ACCEPT_FIRST_CLICK,
			B_ALL_WORKSPACES),
		fCancelled(false)
	{
		fView = new (std::nothrow) NativeSlideView(Bounds(), backBmp, backLock, firstDrawSem);
		if (fView != nullptr)
			AddChild(fView);
	}

	NativeSlideView* SlideView() const { return fView; }
	bool WasCancelled() const { return fCancelled.load(std::memory_order_acquire); }

	void DispatchMessage(BMessage* message, BHandler* handler) override
	{
		if (message != nullptr && message->what == B_KEY_DOWN) {
			int32 key = 0;
			const char* bytes = nullptr;
			message->FindInt32("key", &key);
			message->FindString("bytes", &bytes);
			if (key == 0x01 || (bytes != nullptr && bytes[0] == B_ESCAPE)) {
				fCancelled.store(true, std::memory_order_release);
				return;
			}
		}
		BWindow::DispatchMessage(message, handler);
	}

private:
	NativeSlideView* fView;
	std::atomic<bool> fCancelled;
};

static void
render_slide_frame_into_backbuffer(BBitmap* backBmp, BView* backView,
	const BBitmap* fromBmp, const BBitmap* toBmp, int32 sw, int32 sh,
	float outDx, float outDy, float inDx, float inDy, bool bouncing,
	const char* label, int32 displayWs, int32 totalWs, bool isDark, float pillAlpha)
{
	static constexpr uint32_t kGutterBgra = 0xFF0B1018u;
	int32 odx = static_cast<int32>(std::round(outDx));
	int32 ody = static_cast<int32>(std::round(outDy));

	// Clear gutter / uncovered margins cleanly first
	if (bouncing) {
		if (odx > 0)
			fill_bitmap_rect(backBmp, 0, 0, odx, sh, kGutterBgra);
		else if (odx < 0)
			fill_bitmap_rect(backBmp, sw + odx, 0, -odx, sh, kGutterBgra);
		if (ody > 0)
			fill_bitmap_rect(backBmp, 0, 0, sw, ody, kGutterBgra);
		else if (ody < 0)
			fill_bitmap_rect(backBmp, 0, sh + ody, sw, -ody, kGutterBgra);
		blit_bitmap_rect(fromBmp, 0, 0, backBmp, odx, ody, sw, sh);
	} else {
		int32 idx = static_cast<int32>(std::round(inDx));
		int32 idy = static_cast<int32>(std::round(inDy));

		// Horizontal or vertical gutter strip
		if (idx != odx) {
			int32 gx = (idx >= odx) ? (odx + sw) : (idx + sw);
			int32 gw = (idx >= odx) ? (idx - gx) : (odx - gx);
			if (gw > 0)
				fill_bitmap_rect(backBmp, gx, 0, gw, sh, kGutterBgra);
		}
		if (idy != ody) {
			int32 gy = (idy >= ody) ? (ody + sh) : (idy + sh);
			int32 gh = (idy >= ody) ? (idy - gy) : (ody - gy);
			if (gh > 0)
				fill_bitmap_rect(backBmp, 0, gy, sw, gh, kGutterBgra);
		}

		blit_bitmap_rect(fromBmp, 0, 0, backBmp, odx, ody, sw, sh);
		if (toBmp != nullptr)
			blit_bitmap_rect(toBmp, 0, 0, backBmp, idx, idy, sw, sh);
	}

	if (pillAlpha > 0.02f && backView != nullptr && backBmp->Lock()) {
		draw_space_indicator_pill(backView, sw, sh, label, displayWs, totalWs,
			isDark, pillAlpha);
		backView->Sync();
		backBmp->Unlock();
	}
}

} // namespace

int32_t
renku_mc_run_native_workspace_slide(int32_t from_ws, int32_t target_ws,
	float dir_x, float dir_y, int32_t total_workspaces, const char* label,
	uint8_t is_dark, float preview_progress, uint8_t keep_open,
	uint8_t reduce_motion, uint8_t force_overlay)
{
	ScopedBApp app("application/x-vnd.RenkuOS-MissionControl");

	// Resolve real layout/current workspace if caller passed sentinel -2
	int32 curWs = (from_ws >= 0) ? from_ws : current_workspace();
	uint32 cols = 1, rows = 1;
	BPrivate::get_workspaces_layout(&cols, &rows);
	int32 totalWs = (total_workspaces > 0) ? total_workspaces
		: std::max<int32>(1, static_cast<int32>(cols * rows));

	// Resolve target workspace from direction if caller passed sentinel -2
	int32 dstWs = target_ws;
	if (dstWs == -2) {
		if (dir_x < -0.5f)
			dstWs = (curWs > 0) ? (curWs - 1) : -1;
		else if (dir_x > 0.5f)
			dstWs = (curWs + 1 < totalWs) ? (curWs + 1) : -1;
		else if (dir_y < -0.5f)
			dstWs = (curWs >= static_cast<int32>(cols)) ? (curWs - static_cast<int32>(cols)) : -1;
		else if (dir_y > 0.5f)
			dstWs = (curWs + static_cast<int32>(cols) < totalWs)
				? (curWs + static_cast<int32>(cols)) : -1;
		else
			dstWs = -1;
	}

	// Recompute slide vector if horizontal wrap across rows
	float slideDirX = dir_x;
	float slideDirY = dir_y;
	if (dstWs >= 0 && cols > 0) {
		int32 fc = curWs % static_cast<int32>(cols);
		int32 fr = curWs / static_cast<int32>(cols);
		int32 tc = dstWs % static_cast<int32>(cols);
		int32 tr = dstWs / static_cast<int32>(cols);
		if (fc == tc && fr != tr) {
			slideDirX = 0.0f;
			slideDirY = (tr > fr) ? 1.0f : -1.0f;
		} else {
			slideDirX = (dstWs > curWs) ? 1.0f : -1.0f;
			slideDirY = 0.0f;
		}
	}

	// 1. Sync target workspace display_mode BEFORE activating so we NEVER
	//    trigger a hardware modeset / black screen flash!
	if (dstWs >= 0)
		renku_mc_sync_workspace_mode(curWs, dstWs);

	// Delegate to native app_server compositor transition when available
	if (force_overlay == 0 && keep_open == 0 && preview_progress < 0.0f
		&& renku_mc_has_native_workspace_transition() != 0) {
		if (dstWs >= 0) {
			activate_workspace(dstWs);
		} else {
			BounceWorkspaceEdgeFn fn = resolve_bounce_workspace_edge();
			if (fn != nullptr)
				fn(static_cast<int32>(std::round(dir_x)), static_cast<int32>(std::round(dir_y)));
		}
		return 0;
	}

	// Instant snap when reduce_motion is enabled without visual preview
	if (reduce_motion != 0 && preview_progress < 0.0f && keep_open == 0) {
		if (dstWs >= 0)
			activate_workspace(dstWs);
		return 0;
	}

	// 2. Hide both old and new Deskbar for the entire duration of the slide
	//    (RAII guard guarantees restoration on every return path!).
	ScopedDeskbarHide deskbarGuard;

	BScreen screen(B_MAIN_SCREEN_ID);
	if (!screen.IsValid())
		return -1;
	// Wait one retrace after Deskbar Hide()+Sync() so framebuffer has zero Deskbar.
	screen.WaitForRetrace(25000);
	snooze(10000);

	// 3. Capture native 1:1 outgoing workspace framebuffer (WITHOUT Deskbar!).
	BBitmap* fromBmp = nullptr;
	if (screen.GetBitmap(&fromBmp, false) != B_OK || fromBmp == nullptr
		|| fromBmp->Bits() == nullptr) {
		delete fromBmp;
		if (dstWs >= 0)
			activate_workspace(dstWs);
		return -2;
	}

	int32 sw = fromBmp->Bounds().IntegerWidth() + 1;
	int32 sh = fromBmp->Bounds().IntegerHeight() + 1;

	// 4. Create offscreen double-buffer initialized with exact Frame-0 `fromBmp`.
	BBitmap* backBmp = new (std::nothrow) BBitmap(
		BRect(0, 0, static_cast<float>(sw - 1), static_cast<float>(sh - 1)),
		B_RGB32, true);
	if (backBmp == nullptr || backBmp->InitCheck() != B_OK || backBmp->Bits() == nullptr) {
		delete backBmp;
		delete fromBmp;
		if (dstWs >= 0)
			activate_workspace(dstWs);
		return -3;
	}
	BView* backView = new (std::nothrow) BView(backBmp->Bounds(), "slide_back_view",
		B_FOLLOW_NONE, B_WILL_DRAW | B_SUBPIXEL_PRECISE);
	if (backView != nullptr)
		backBmp->AddChild(backView);
	blit_bitmap_rect(fromBmp, 0, 0, backBmp, 0, 0, sw, sh);

	// 5. Open fullscreen borderless overlay OFF-SCREEN at positive x=(sw+64)
	//    so app_server allocates and fills the WindowBuffer with exact Frame-0
	//    `fromBmp` BEFORE moving atomically onto (0, 0) — eliminating the
	//    1-frame zeroed-black WindowBuffer compositor flash!
	BLocker backLock("renku_slide_back");
	sem_id firstDrawSem = create_sem(0, "renku_slide_first_draw");
	float offX = static_cast<float>(sw) + 64.0f;
	NativeSlideWindow* overlay = new (std::nothrow) NativeSlideWindow(
		BRect(offX, 0.0f, offX + static_cast<float>(sw - 1), static_cast<float>(sh - 1)),
		backBmp, &backLock, firstDrawSem);
	if (overlay == nullptr || overlay->SlideView() == nullptr) {
		if (firstDrawSem >= B_OK)
			delete_sem(firstDrawSem);
		delete overlay;
		delete backBmp;
		delete fromBmp;
		if (dstWs >= 0)
			activate_workspace(dstWs);
		return -4;
	}
	overlay->Show();
	if (firstDrawSem >= B_OK) {
		acquire_sem_etc(firstDrawSem, 1, B_RELATIVE_TIMEOUT, 200000);
		delete_sem(firstDrawSem);
	}
	if (overlay->Lock()) {
		if (backLock.Lock()) {
			overlay->SlideView()->DrawBitmap(backBmp, B_ORIGIN);
			overlay->SlideView()->Sync();
			backLock.Unlock();
		}
		overlay->MoveTo(0.0f, 0.0f);
		overlay->Sync();
		overlay->Unlock();
	}
	screen.WaitForRetrace(25000);

	// 6. Switch to target workspace BEHIND the opaque pixel-identical overlay
	//    and composite the incoming workspace 1:1 (WITHOUT Deskbar!).
	BBitmap* toBmp = nullptr;
	bool bouncing = (dstWs < 0);
	if (!bouncing) {
		BPrivate::keep_window_previews(true);
		activate_workspace(dstWs);
		// Let newly activated workspace windows & Tracker Desktop flush buffers
		snooze(45000);
		toBmp = compose_workspace_bitmap_no_deskbar(dstWs, sw, sh);
	}

	// Build final localized label (`"<prefix> <N>"`)
	int32 displayWs = bouncing ? curWs : dstWs;
	BString fullLabel;
	if (label != nullptr && label[0] != '\0')
		fullLabel.SetToFormat("%s %" B_PRId32, label, displayWs + 1);
	else
		fullLabel.SetToFormat("Workspace %" B_PRId32, displayWs + 1);

	bool darkMode = (is_dark != 0);
	if (is_dark == 2) {
		rgb_color fg = ui_color(B_PANEL_TEXT_COLOR);
		rgb_color bg = ui_color(B_PANEL_BACKGROUND_COLOR);
		darkMode = (fg.Brightness() > bg.Brightness());
	}

	static constexpr float kGutterPx = 28.0f;
	static constexpr float kBouncePeakPx = 54.0f;
	static constexpr float kSlideDurSecs = 0.28f;
	static constexpr float kBounceDurSecs = 0.20f;

	auto evalAndPresent = [&](float u, bool hidePill) {
		u = std::clamp(u, 0.0f, 1.0f);
		float outDx = 0.0f, outDy = 0.0f, inDx = 0.0f, inDy = 0.0f;
		float pillAlpha = 0.0f;
		if (bouncing) {
			float wave = (u <= 0.0f || u >= 1.0f) ? 0.0f
				: std::sin(3.14159265f * u) * (1.0f - 0.35f * u) * kBouncePeakPx;
			outDx = -slideDirX * wave;
			outDy = -slideDirY * wave;
			pillAlpha = hidePill ? 0.0f : std::clamp(1.0f - std::fabs(u - 0.5f) * 1.6f, 0.35f, 1.0f);
		} else {
			float inv = 1.0f - u;
			float eased = 1.0f - (inv * inv * inv * inv * inv); // EaseOutQuint
			float spanX = static_cast<float>(sw) + kGutterPx;
			float spanY = static_cast<float>(sh) + kGutterPx;
			outDx = -slideDirX * spanX * eased;
			outDy = -slideDirY * spanY * eased;
			inDx = slideDirX * spanX * (1.0f - eased);
			inDy = slideDirY * spanY * (1.0f - eased);
			if (!hidePill) {
				if (preview_progress >= 0.0f)
					pillAlpha = 1.0f;
				else if (eased < 0.15f)
					pillAlpha = std::clamp(eased / 0.15f, 0.4f, 1.0f);
				else if (eased > 0.85f)
					pillAlpha = std::clamp((1.0f - eased) / 0.15f, 0.0f, 1.0f);
				else
					pillAlpha = 1.0f;
			}
		}

		if (backLock.Lock()) {
			render_slide_frame_into_backbuffer(backBmp, backView, fromBmp, toBmp,
				sw, sh, outDx, outDy, inDx, inDy, bouncing, fullLabel.String(),
				displayWs, totalWs, darkMode, pillAlpha);
			backLock.Unlock();
		}
		if (overlay->Lock()) {
			if (backLock.Lock()) {
				overlay->SlideView()->DrawBitmap(backBmp, B_ORIGIN);
				overlay->SlideView()->Sync();
				backLock.Unlock();
			}
			overlay->Unlock();
		}
	};

	if (preview_progress >= 0.0f) {
		evalAndPresent(preview_progress, false);
		while (keep_open != 0 && !overlay->WasCancelled())
			snooze(25000);
	} else {
		float duration = bouncing ? kBounceDurSecs : kSlideDurSecs;
		bigtime_t animStart = system_time();
		for (;;) {
			if (overlay->WasCancelled())
				break;
			bigtime_t frameStart = system_time();
			float elapsed = static_cast<float>(frameStart - animStart) / 1000000.0f;
			float u = std::clamp(elapsed / duration, 0.0f, 1.0f);
			evalAndPresent(u, false);
			if (u >= 1.0f)
				break;
			screen.WaitForRetrace(20000);
			bigtime_t frameElapsed = system_time() - frameStart;
			if (frameElapsed < 15000)
				snooze(15000 - frameElapsed);
		}
		// Present final clean settled frame (no pill) matching live Workspace B 1:1
		evalAndPresent(1.0f, true);
		screen.WaitForRetrace(20000);
		if (keep_open != 0) {
			while (!overlay->WasCancelled())
				snooze(25000);
		}
	}

	// 7. Tear down overlay window BEFORE deleting bitmaps, then restore Deskbar!
	thread_id winThread = overlay->Thread();
	if (overlay->Lock())
		overlay->Quit();
	if (winThread >= 0) {
		status_t dummy = 0;
		wait_for_thread(winThread, &dummy);
	}
	delete toBmp;
	delete backBmp;
	delete fromBmp;

	// Restore Deskbar cleanly on the destination workspace
	deskbarGuard.Restore();
	return 0;
}

} // extern "C"
