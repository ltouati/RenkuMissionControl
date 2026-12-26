// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

#include <Application.h>
#include <Bitmap.h>
#include <Deskbar.h>
#include <Entry.h>
#include <File.h>
#include <InterfaceDefs.h>
#include <Message.h>
#include <NodeInfo.h>
#include <OS.h>
#include <Rect.h>
#include <Roster.h>
#include <Screen.h>
#include <String.h>
#include <Window.h>

#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <dlfcn.h>
#include <unistd.h>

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

	BDeskbar deskbar;
	BRect df = deskbar.Frame();
	if (df.IsValid() && df.Width() > 0.0f && df.Height() > 0.0f) {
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
	BPrivate::set_workspaces_layout(static_cast<uint32>(cols),
		static_cast<uint32>(rows));
	return 0;
}

int32_t
renku_mc_keep_previews(uint8_t keep)
{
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

} // extern "C"
