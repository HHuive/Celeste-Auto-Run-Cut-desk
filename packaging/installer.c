// Celeste Auto Run Cut desk - native Windows installer (single EXE, payload appended as zip)
// Build layout: installer_stub.exe + payload.zip + uint64(payload_size) + "CUTPAY01"
// Payload zip contains: CelesteAutoRunCutDesk.exe, app/backend/clearcut-console.exe, app/frontend/dist,
// app/plugins, tools/cut.py, tools/ffmpeg/bin/ffmpeg.exe, tools/python, mod/ClearCut.zip, docs, README, LICENSE.
#define WIN32_LEAN_AND_MEAN
#define _WIN32_WINNT 0x0601
#include <windows.h>
#include <commctrl.h>
#include <shlobj.h>
#include <objbase.h>
#include <shellapi.h>
#include <stdio.h>
#include <stdlib.h>
#include <stdint.h>
#include <wchar.h>

#define APP_TITLE L"Celeste Auto Run Cut desk \u5b89\u88c5\u7a0b\u5e8f"
#define APP_FULL L"Celeste Auto Run Cut desk \u00b7 \u851a\u84dd\u8dd1\u56fe\u81ea\u52a8\u526a\u8f91\u53f0"
#define ID_EDIT_DEST 1001
#define ID_BTN_BROWSE_DEST 1002
#define ID_CHK_DESKTOP 1003
#define ID_CHK_START 1004
#define ID_CHK_MOD 1005
#define ID_EDIT_CELESTE 1006
#define ID_BTN_BROWSE_CELESTE 1007
#define ID_BTN_INSTALL 1008
#define ID_BTN_CLOSE 1009
#define ID_PROGRESS 1010
#define ID_STATUS 1011
#define ID_CHK_LAUNCH 1012

typedef struct {
    wchar_t dest[MAX_PATH];
    wchar_t celeste[MAX_PATH];
    BOOL desktop;
    BOOL startmenu;
    BOOL install_mod;
    BOOL launch;
} InstallOpts;

static HWND g_hwnd = NULL;
static wchar_t g_err[1024] = L"";

static void set_err(const wchar_t *text) {
    wcsncpy(g_err, text, 1023);
    g_err[1023] = 0;
}

static void log_line(const wchar_t *text) {
    wchar_t tmp[MAX_PATH], path[MAX_PATH];
    if (GetTempPathW(MAX_PATH, tmp) == 0) return;
    swprintf(path, MAX_PATH, L"%lsCelesteAutoRunCutDesk-setup.log", tmp);
    FILE *f = NULL;
    f = _wfopen(path, L"a, ccs=UTF-8");
    if (f) {
        fwprintf(f, L"%ls\n", text);
        fclose(f);
    }
}

static BOOL file_exists_w(const wchar_t *p) {
    DWORD a = GetFileAttributesW(p);
    return a != INVALID_FILE_ATTRIBUTES && !(a & FILE_ATTRIBUTE_DIRECTORY);
}

static BOOL dir_exists_w(const wchar_t *p) {
    DWORD a = GetFileAttributesW(p);
    return a != INVALID_FILE_ATTRIBUTES && (a & FILE_ATTRIBUTE_DIRECTORY);
}

static void join_path(wchar_t *out, size_t n, const wchar_t *a, const wchar_t *b) {
    if (a[0] && b[0] && b[0] != L'\\')
        swprintf(out, n, L"%ls\\%ls", a, b);
    else
        swprintf(out, n, L"%ls%ls", a, b);
}

static BOOL ensure_dir(const wchar_t *path) {
    wchar_t tmp[MAX_PATH];
    wcsncpy(tmp, path, MAX_PATH - 1);
    tmp[MAX_PATH - 1] = 0;
    if (wcslen(tmp) < 3) return FALSE;
    for (wchar_t *p = tmp + 3; *p; ++p) {
        if (*p == L'\\') {
            *p = 0;
            CreateDirectoryW(tmp, NULL);
            *p = L'\\';
        }
    }
    if (CreateDirectoryW(tmp, NULL)) return TRUE;
    return GetLastError() == ERROR_ALREADY_EXISTS && dir_exists_w(tmp);
}

static BOOL run_and_wait_w(const wchar_t *cmd, DWORD *exit_code) {
    wchar_t buf[4096];
    wcsncpy(buf, cmd, 4095);
    buf[4095] = 0;
    STARTUPINFOW si;
    PROCESS_INFORMATION pi;
    memset(&si, 0, sizeof(si));
    memset(&pi, 0, sizeof(pi));
    si.cb = sizeof(si);
    if (!CreateProcessW(NULL, buf, NULL, NULL, FALSE, CREATE_NO_WINDOW, NULL, NULL, &si, &pi))
        return FALSE;
    DWORD wr = WaitForSingleObject(pi.hProcess, 300000);
    DWORD ec = 1;
    if (wr == WAIT_OBJECT_0) GetExitCodeProcess(pi.hProcess, &ec);
    CloseHandle(pi.hThread);
    CloseHandle(pi.hProcess);
    if (exit_code) *exit_code = ec;
    return wr == WAIT_OBJECT_0;
}

static BOOL extract_zip_to(const wchar_t *zip, const wchar_t *dest) {
    if (!ensure_dir(dest)) {
        set_err(L"\u65e0\u6cd5\u521b\u5efa\u76ee\u6807\u76ee\u5f55\u3002");
        return FALSE;
    }
    wchar_t sysroot[MAX_PATH];
    if (GetEnvironmentVariableW(L"SystemRoot", sysroot, MAX_PATH) == 0)
        wcsncpy(sysroot, L"C:\\Windows", MAX_PATH - 1);
    wchar_t tar[MAX_PATH], cmd[4096];
    join_path(tar, MAX_PATH, sysroot, L"System32\\tar.exe");
    DWORD ec = 1;
    BOOL ok = FALSE;
    if (file_exists_w(tar)) {
        swprintf(cmd, 4096, L"\"%ls\" -xf \"%ls\" -C \"%ls\"", tar, zip, dest);
        if (run_and_wait_w(cmd, &ec) && ec == 0) ok = TRUE;
    }
    if (!ok) {
        swprintf(cmd, 4096,
                 L"powershell.exe -NoProfile -ExecutionPolicy Bypass -NonInteractive -Command \"Expand-Archive -LiteralPath '%ls' -DestinationPath '%ls' -Force\"",
                 zip, dest);
        if (run_and_wait_w(cmd, &ec) && ec == 0) ok = TRUE;
    }
    if (!ok) set_err(L"\u89e3\u538b\u7f29\u5931\u8d25\uff08tar.exe / PowerShell Expand-Archive\uff09\u3002");
    return ok;
}

static BOOL extract_payload(const wchar_t *dest, wchar_t *tmp_zip_out, size_t tmp_n) {
    static const char MAGIC[8] = {'C', 'U', 'T', 'P', 'A', 'Y', '0', '1'};
    wchar_t self[MAX_PATH];
    if (GetModuleFileNameW(NULL, self, MAX_PATH) == 0) {
        set_err(L"\u65e0\u6cd5\u5b9a\u4f4d\u5b89\u88c5\u7a0b\u5e8f\u672c\u8eab\u3002");
        return FALSE;
    }
    FILE *f = NULL;
    f = _wfopen(self, L"rb");
    if (!f) {
        set_err(L"\u65e0\u6cd5\u6253\u5f00\u5b89\u88c5\u7a0b\u5e8f\u672c\u8eab\u3002");
        return FALSE;
    }
    _fseeki64(f, 0, SEEK_END);
    int64_t total = _ftelli64(f);
    if (total < 32) {
        fclose(f);
        set_err(L"\u5b89\u88c5\u5305\u635f\u574f\uff08\u7f3a\u5c11\u5d29\u8f7d\u6570\u636e\uff09\u3002");
        return FALSE;
    }
    _fseeki64(f, total - 16, SEEK_SET);
    uint64_t pay_len = 0;
    char magic[8];
    if (fread(&pay_len, 1, 8, f) != 8 || fread(magic, 1, 8, f) != 8 || memcmp(magic, MAGIC, 8) != 0) {
        fclose(f);
        set_err(L"\u5b89\u88c5\u5305\u7ed3\u6784\u65e0\u6548\uff08\u627e\u4e0d\u5230\u5d29\u8f7d\u6807\u8bb0\uff09\uff0c\u8bf7\u91cd\u65b0\u4e0b\u8f7d\u3002");
        return FALSE;
    }
    int64_t offset = total - 16 - (int64_t)pay_len;
    if (offset < 0 || pay_len == 0 || pay_len > (uint64_t)total) {
        fclose(f);
        set_err(L"\u5b89\u88c5\u5305\u5927\u5c0f\u5f02\u5e38\uff0c\u8bf7\u91cd\u65b0\u4e0b\u8f7d\u3002");
        return FALSE;
    }
    wchar_t tmpdir[MAX_PATH], tmpzip[MAX_PATH];
    if (GetTempPathW(MAX_PATH, tmpdir) == 0) {
        fclose(f);
        set_err(L"\u65e0\u6cd5\u83b7\u53d6\u4e34\u65f6\u76ee\u5f55\u3002");
        return FALSE;
    }
    swprintf(tmpzip, MAX_PATH, L"%lscarut_payload_%lu.zip", tmpdir, GetCurrentProcessId());
    FILE *out = NULL;
    out = _wfopen(tmpzip, L"wb");
    if (!out) {
        fclose(f);
        set_err(L"\u65e0\u6cd5\u521b\u5efa\u4e34\u65f6\u6587\u4ef6\u3002");
        return FALSE;
    }
    _fseeki64(f, offset, SEEK_SET);
    char buf[262144];
    uint64_t left = pay_len;
    BOOL copy_ok = TRUE;
    while (left > 0) {
        size_t want = left > sizeof(buf) ? sizeof(buf) : (size_t)left;
        size_t got = fread(buf, 1, want, f);
        if (got == 0) {
            copy_ok = FALSE;
            break;
        }
        if (fwrite(buf, 1, got, out) != got) {
            copy_ok = FALSE;
            break;
        }
        left -= got;
    }
    fclose(out);
    fclose(f);
    if (!copy_ok) {
        _wremove(tmpzip);
        set_err(L"\u89e3\u51b3\u5d29\u8f7d\u6570\u636e\u5931\u8d25\uff08\u789f\u76d8\u7a7a\u95f4\u4e0d\u8db3\uff1f\uff09\u3002");
        return FALSE;
    }
    if (!extract_zip_to(tmpzip, dest)) {
        _wremove(tmpzip);
        return FALSE;
    }
    wcsncpy(tmp_zip_out, tmpzip, tmp_n - 1);
    tmp_zip_out[tmp_n - 1] = 0;
    return TRUE;
}

// Minimal JSON string/int readers for OBS obs-websocket config.json
static const char *find_json_key(const char *json, const char *key) {
    char pat[128];
    snprintf(pat, sizeof(pat), "\"%s\"", key);
    const char *p = strstr(json, pat);
    if (!p) return NULL;
    p += strlen(pat);
    while (*p == ' ' || *p == '\t' || *p == '\r' || *p == '\n' || *p == ':') p++;
    return p;
}

static BOOL json_get_string(const char *json, const char *key, char *out, size_t n) {
    const char *p = find_json_key(json, key);
    if (!p || *p != '"') return FALSE;
    p++;
    size_t i = 0;
    while (*p && *p != '"' && i + 1 < n) {
        char ch = *p++;
        if (ch == '\\' && p[0]) {
            ch = *p++;
            if (ch == 'n') ch = '\n';
            else if (ch == 't') ch = '\t';
        }
        out[i++] = ch;
    }
    out[i] = 0;
    return TRUE;
}

static long json_get_int(const char *json, const char *key, long def) {
    const char *p = find_json_key(json, key);
    if (!p) return def;
    char *end = NULL;
    long v = strtol(p, &end, 10);
    return end == p ? def : v;
}

static void json_escape(const char *in, char *out, size_t n) {
    size_t i = 0;
    for (const char *p = in; *p && i + 2 < n; ++p) {
        if (*p == '"' || *p == '\\') {
            out[i++] = '\\';
            out[i++] = *p;
        } else if (*p == '\n') {
            out[i++] = '\\';
            out[i++] = 'n';
        } else {
            out[i++] = *p;
        }
    }
    out[i] = 0;
}

static void setup_obs_json(const wchar_t *install_dir) {
    wchar_t obs_path[MAX_PATH];
    join_path(obs_path, MAX_PATH, install_dir, L"app\\backend\\obs.json");
    if (file_exists_w(obs_path)) return; // never overwrite user config
    char password[512] = "";
    long port = 4455;
    wchar_t appdata[MAX_PATH];
    if (GetEnvironmentVariableW(L"APPDATA", appdata, MAX_PATH) > 0) {
        wchar_t cfg_path[MAX_PATH];
        join_path(cfg_path, MAX_PATH, appdata, L"obs-studio\\plugin_config\\obs-websocket\\config.json");
        FILE *f = NULL;
        f = _wfopen(cfg_path, L"rb");
        if (f) {
            char raw[65536];
            size_t n = fread(raw, 1, sizeof(raw) - 1, f);
            raw[n] = 0;
            fclose(f);
            json_get_string(raw, "server_password", password, sizeof(password));
            port = json_get_int(raw, "server_port", 4455);
            if (port <= 0 || port > 65535) port = 4455;
        }
    }
    char esc[1024];
    json_escape(password, esc, sizeof(esc));
    char body[2048];
    snprintf(body, sizeof(body), "{\"password\":\"%s\",\"port\":%ld,\"scene\":\"\"}\r\n", esc, port);
    wchar_t parent[MAX_PATH];
    wcsncpy(parent, obs_path, MAX_PATH - 1);
    parent[MAX_PATH - 1] = 0;
    wchar_t *slash = wcsrchr(parent, L'\\');
    if (slash) *slash = 0;
    ensure_dir(parent);
    FILE *out = NULL;
    out = _wfopen(obs_path, L"wb");
    if (out) {
        fwrite(body, 1, strlen(body), out);
        fclose(out);
    }
}

static BOOL check_celeste_dir(const wchar_t *dir) {
    if (!dir || !dir[0]) return FALSE;
    wchar_t exe[MAX_PATH];
    join_path(exe, MAX_PATH, dir, L"Celeste.exe");
    return file_exists_w(exe);
}

static BOOL reg_get_string_w(HKEY root, const wchar_t *sub, const wchar_t *name, wchar_t *out, DWORD n) {
    HKEY hk = NULL;
    if (RegOpenKeyExW(root, sub, 0, KEY_READ, &hk) != ERROR_SUCCESS) return FALSE;
    DWORD type = 0, sz = n * sizeof(wchar_t);
    LONG r = RegQueryValueExW(hk, name, NULL, &type, (LPBYTE)out, &sz);
    RegCloseKey(hk);
    if (r == ERROR_SUCCESS && type == REG_SZ && sz >= sizeof(wchar_t)) {
        out[(sz / sizeof(wchar_t)) - 1] = 0;
        return TRUE;
    }
    return FALSE;
}

static BOOL detect_celeste(wchar_t *out, size_t n) {
    wchar_t dir[MAX_PATH];
    if (GetEnvironmentVariableW(L"CELESTE_DIR", dir, MAX_PATH) > 0 && check_celeste_dir(dir)) {
        wcsncpy(out, dir, n - 1);
        out[n - 1] = 0;
        return TRUE;
    }
    wchar_t steam[MAX_PATH];
    if (reg_get_string_w(HKEY_CURRENT_USER, L"Software\\Valve\\Steam", L"SteamPath", steam, MAX_PATH)) {
        wchar_t cel[MAX_PATH];
        swprintf(cel, MAX_PATH, L"%ls\\steamapps\\common\\Celeste", steam);
        if (check_celeste_dir(cel)) {
            wcsncpy(out, cel, n - 1);
            out[n - 1] = 0;
            return TRUE;
        }
    }
    if (reg_get_string_w(HKEY_LOCAL_MACHINE, L"SOFTWARE\\WOW6432Node\\Valve\\Steam", L"InstallPath", steam, MAX_PATH)) {
        wchar_t cel[MAX_PATH];
        swprintf(cel, MAX_PATH, L"%ls\\steamapps\\common\\Celeste", steam);
        if (check_celeste_dir(cel)) {
            wcsncpy(out, cel, n - 1);
            out[n - 1] = 0;
            return TRUE;
        }
    }
    const wchar_t *cands[] = {
        L"C:\\Program Files (x86)\\Steam\\steamapps\\common\\Celeste",
        L"C:\\Program Files\\Steam\\steamapps\\common\\Celeste",
        L"D:\\Steam\\steamapps\\common\\Celeste",
        L"D:\\SteamLibrary\\steamapps\\common\\Celeste",
        L"C:\\SteamLibrary\\steamapps\\common\\Celeste",
        L"E:\\Steam\\steamapps\\common\\Celeste",
        L"E:\\SteamLibrary\\steamapps\\common\\Celeste"
    };
    for (size_t i = 0; i < sizeof(cands) / sizeof(cands[0]); i++) {
        if (check_celeste_dir(cands[i])) {
            wcsncpy(out, cands[i], n - 1);
            out[n - 1] = 0;
            return TRUE;
        }
    }
    return FALSE;
}

static void default_install_dir(wchar_t *out, size_t n) {
    wchar_t base[MAX_PATH];
    if (GetEnvironmentVariableW(L"LOCALAPPDATA", base, MAX_PATH) == 0) {
        if (GetEnvironmentVariableW(L"USERPROFILE", base, MAX_PATH) == 0)
            wcsncpy(base, L"C:\\CelesteAutoRunCutDesk", MAX_PATH - 1);
    }
    swprintf(out, n, L"%ls\\Programs\\CelesteAutoRunCutDesk", base);
}

static BOOL create_shortcut_w(const wchar_t *lnk_path, const wchar_t *target, const wchar_t *workdir, const wchar_t *desc) {
    IShellLinkW *psl = NULL;
    IPersistFile *pf = NULL;
    HRESULT hr = CoCreateInstance(&CLSID_ShellLink, NULL, CLSCTX_INPROC_SERVER, &IID_IShellLinkW, (void **)&psl);
    if (FAILED(hr) || !psl) return FALSE;
    psl->lpVtbl->SetPath(psl, target);
    psl->lpVtbl->SetWorkingDirectory(psl, workdir);
    psl->lpVtbl->SetDescription(psl, desc);
    hr = psl->lpVtbl->QueryInterface(psl, &IID_IPersistFile, (void **)&pf);
    if (SUCCEEDED(hr) && pf) {
        hr = pf->lpVtbl->Save(pf, lnk_path, TRUE);
        pf->lpVtbl->Release(pf);
    }
    psl->lpVtbl->Release(psl);
    return SUCCEEDED(hr);
}

static BOOL do_install(const InstallOpts *o, HWND hwnd, BOOL silent) {
    (void)silent;
    g_err[0] = 0;
    if (!o->dest[0]) {
        set_err(L"\u5b89\u88c5\u76ee\u5f55\u4e0d\u80fd\u4e3a\u7a7a\u3002");
        return FALSE;
    }
    HWND prog = hwnd ? GetDlgItem(hwnd, ID_PROGRESS) : NULL;
    HWND status = hwnd ? GetDlgItem(hwnd, ID_STATUS) : NULL;
    if (prog) SendMessageW(prog, PBM_SETPOS, 8, 0);
    if (status) SetWindowTextW(status, L"\u6b63\u5728\u89e3\u538b\u7ec4\u4ef6\uff08\u540e\u53f0\u3001\u7f51\u9875\u63a7\u5236\u53f0\u3001ffmpeg\u3001Python\u3001\u526a\u8f91\u811a\u672c\uff09\u2026");
    if (hwnd) UpdateWindow(hwnd);
    log_line(L"=== install start ===");

    wchar_t tmpzip[MAX_PATH];
    tmpzip[0] = 0;
    if (!extract_payload(o->dest, tmpzip, MAX_PATH)) {
        log_line(g_err);
        return FALSE;
    }
    if (tmpzip[0]) _wremove(tmpzip);
    if (prog) SendMessageW(prog, PBM_SETPOS, 72, 0);

    wchar_t exe[MAX_PATH], backend[MAX_PATH], python[MAX_PATH], cut[MAX_PATH], ffmpeg[MAX_PATH];
    join_path(exe, MAX_PATH, o->dest, L"CelesteAutoRunCutDesk.exe");
    join_path(backend, MAX_PATH, o->dest, L"app\\backend\\clearcut-console.exe");
    join_path(python, MAX_PATH, o->dest, L"tools\\python\\python.exe");
    join_path(cut, MAX_PATH, o->dest, L"tools\\cut.py");
    join_path(ffmpeg, MAX_PATH, o->dest, L"tools\\ffmpeg\\bin\\ffmpeg.exe");
    if (!file_exists_w(exe) || !file_exists_w(backend) || !file_exists_w(cut) || !file_exists_w(ffmpeg)) {
        set_err(L"\u89e3\u538b\u540e\u7f3a\u5c11\u5173\u952e\u6587\u4ef6\uff08\u542f\u52a8\u5668/\u540e\u53f0/cut.py/ffmpeg\uff09\uff0c\u5b89\u88c5\u5305\u53ef\u80fd\u4e0d\u5b8c\u6574\u3002");
        if (!file_exists_w(python)) { /* python optional here; bundled normally */ }
        log_line(g_err);
        return FALSE;
    }
    setup_obs_json(o->dest);
    if (prog) SendMessageW(prog, PBM_SETPOS, 82, 0);

    // 可选：把随包附带的 mod zip 安装进 Celeste\Mods\ClearCut
    if (o->install_mod) {
        if (o->celeste[0] && check_celeste_dir(o->celeste)) {
            if (status) SetWindowTextW(status, L"\u6b63\u5728\u628a mod \u5b89\u88c5\u5230 Celeste\\Mods\\ClearCut\u2026");
            if (hwnd) UpdateWindow(hwnd);
            wchar_t modzip[MAX_PATH], mods_dir[MAX_PATH], target[MAX_PATH];
            join_path(modzip, MAX_PATH, o->dest, L"mod\\ClearCut.zip");
            join_path(mods_dir, MAX_PATH, o->celeste, L"Mods");
            join_path(target, MAX_PATH, mods_dir, L"ClearCut");
            ensure_dir(mods_dir);
            ensure_dir(target);
            if (!file_exists_w(modzip) || !extract_zip_to(modzip, target)) {
                wchar_t msg[512];
                swprintf(msg, 512, L"mod \u5b89\u88c5\u5931\u8d25\uff1a\n%ls\n\uff08\u53ef\u7a0d\u540e\u624b\u52a8\u628a %ls\\mod\\ClearCut.zip \u89e3\u538b\u5230 Celeste\\Mods\\ClearCut\uff09", g_err, o->dest);
                log_line(msg);
                if (!silent) MessageBoxW(hwnd, msg, APP_TITLE, MB_ICONWARNING | MB_OK);
            }
        } else if (o->celeste[0] || !silent) {
            log_line(L"Celeste directory not valid, skip mod install");
        }
    }
    if (prog) SendMessageW(prog, PBM_SETPOS, 92, 0);

    if (o->desktop || o->startmenu) {
        if (status) SetWindowTextW(status, L"\u6b63\u5728\u521b\u5efa\u5feb\u6377\u65b9\u5f0f\u2026");
        if (hwnd) UpdateWindow(hwnd);
        wchar_t dir[MAX_PATH];
        if (o->desktop && SHGetFolderPathW(NULL, CSIDL_DESKTOPDIRECTORY, NULL, SHGFP_TYPE_CURRENT, dir) == S_OK) {
            wchar_t lnk[MAX_PATH];
            join_path(lnk, MAX_PATH, dir, L"Celeste Auto Run Cut desk.lnk");
            create_shortcut_w(lnk, exe, o->dest, APP_FULL);
        }
        if (o->startmenu && SHGetFolderPathW(NULL, CSIDL_PROGRAMS, NULL, SHGFP_TYPE_CURRENT, dir) == S_OK) {
            wchar_t lnk[MAX_PATH];
            join_path(lnk, MAX_PATH, dir, L"Celeste Auto Run Cut desk.lnk");
            create_shortcut_w(lnk, exe, o->dest, APP_FULL);
        }
    }
    if (prog) SendMessageW(prog, PBM_SETPOS, 100, 0);
    if (status) SetWindowTextW(status, L"\u5b89\u88c5\u5b8c\u6210\u3002");
    log_line(L"=== install done ===");
    return TRUE;
}

static void browse_folder(HWND hwnd, int edit_id, const wchar_t *title) {
    BROWSEINFOW bi;
    memset(&bi, 0, sizeof(bi));
    bi.hwndOwner = hwnd;
    bi.lpszTitle = title;
    bi.ulFlags = BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE;
    PIDLIST_ABSOLUTE pidl = SHBrowseForFolderW(&bi);
    if (!pidl) return;
    wchar_t path[MAX_PATH];
    if (SHGetPathFromIDListW(pidl, path)) SetDlgItemTextW(hwnd, edit_id, path);
    CoTaskMemFree(pidl);
}

static LRESULT CALLBACK WndProc(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp) {
    switch (msg) {
    case WM_CREATE: {
        g_hwnd = hwnd;
        HFONT font = CreateFontW(-15, 0, 0, 0, FW_NORMAL, FALSE, FALSE, FALSE, DEFAULT_CHARSET,
                                 OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY,
                                 DEFAULT_PITCH | FF_DONTCARE, L"Microsoft YaHei UI");
        HFONT bold = CreateFontW(-20, 0, 0, 0, FW_SEMIBOLD, FALSE, FALSE, FALSE, DEFAULT_CHARSET,
                                 OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY,
                                 DEFAULT_PITCH | FF_DONTCARE, L"Microsoft YaHei UI");
        HWND w;
        w = CreateWindowExW(0, L"STATIC", APP_FULL, WS_CHILD | WS_VISIBLE | SS_LEFT, 20, 14, 600, 32, hwnd, NULL, NULL, NULL);
        SendMessageW(w, WM_SETFONT, (WPARAM)bold, TRUE);
        w = CreateWindowExW(0, L"STATIC",
            L"\u4e00\u6b21\u88c5\u597d\u672c\u5730\u540e\u53f0\u3001\u7f51\u9875\u63a7\u5236\u53f0\u3001\u526a\u8f91\u811a\u672c\u3001ffmpeg\u3001Python \u8fd0\u884c\u65f6\u4e0e Celeste mod\u3002"
            L"\r\n\u88c5\u5b8c\u540e\u53cc\u51fb\u684c\u9762\u5feb\u6377\u65b9\u5f0f\u5373\u53ef\uff08\u6d4f\u89c8\u5668\u63a7\u5236\u53f0\u81ea\u52a8\u6253\u5f00\uff09\u3002",
            WS_CHILD | WS_VISIBLE | SS_LEFT, 20, 50, 610, 44, hwnd, NULL, NULL, NULL);
        SendMessageW(w, WM_SETFONT, (WPARAM)font, TRUE);

        w = CreateWindowExW(0, L"STATIC", L"\u5b89\u88c5\u76ee\u5f55\uff1a", WS_CHILD | WS_VISIBLE | SS_LEFT, 20, 102, 100, 22, hwnd, NULL, NULL, NULL);
        SendMessageW(w, WM_SETFONT, (WPARAM)font, TRUE);
        w = CreateWindowExW(0, L"EDIT", L"", WS_CHILD | WS_VISIBLE | WS_BORDER | ES_AUTOHSCROLL, 20, 126, 500, 24, hwnd, (HMENU)ID_EDIT_DEST, NULL, NULL);
        SendMessageW(w, WM_SETFONT, (WPARAM)font, TRUE);
        w = CreateWindowExW(0, L"BUTTON", L"\u6d4f\u89c8\u2026", WS_CHILD | WS_VISIBLE | BS_PUSHBUTTON, 530, 125, 96, 26, hwnd, (HMENU)ID_BTN_BROWSE_DEST, NULL, NULL);
        SendMessageW(w, WM_SETFONT, (WPARAM)font, TRUE);

        w = CreateWindowExW(0, L"BUTTON", L"\u521b\u5efa\u684c\u9762\u5feb\u6377\u65b9\u5f0f", WS_CHILD | WS_VISIBLE | BS_AUTOCHECKBOX, 20, 164, 180, 22, hwnd, (HMENU)ID_CHK_DESKTOP, NULL, NULL);
        SendMessageW(w, WM_SETFONT, (WPARAM)font, TRUE);
        w = CreateWindowExW(0, L"BUTTON", L"\u521b\u5efa\u5f00\u59cb\u83dc\u5355\u5feb\u6377\u65b9\u5f0f", WS_CHILD | WS_VISIBLE | BS_AUTOCHECKBOX, 220, 164, 200, 22, hwnd, (HMENU)ID_CHK_START, NULL, NULL);
        SendMessageW(w, WM_SETFONT, (WPARAM)font, TRUE);

        w = CreateWindowExW(0, L"BUTTON", L"\u540c\u65f6\u628a mod \u5b89\u88c5\u5230 Celeste \\ Mods \\ ClearCut\uff08\u63a8\u8350\uff09",
                            WS_CHILD | WS_VISIBLE | BS_AUTOCHECKBOX, 20, 200, 420, 22, hwnd, (HMENU)ID_CHK_MOD, NULL, NULL);
        SendMessageW(w, WM_SETFONT, (WPARAM)font, TRUE);
        w = CreateWindowExW(0, L"STATIC", L"Celeste \u5b89\u88c5\u76ee\u5f55\uff1a", WS_CHILD | WS_VISIBLE | SS_LEFT, 20, 232, 130, 22, hwnd, NULL, NULL, NULL);
        SendMessageW(w, WM_SETFONT, (WPARAM)font, TRUE);
        w = CreateWindowExW(0, L"EDIT", L"", WS_CHILD | WS_VISIBLE | WS_BORDER | ES_AUTOHSCROLL, 155, 229, 365, 24, hwnd, (HMENU)ID_EDIT_CELESTE, NULL, NULL);
        SendMessageW(w, WM_SETFONT, (WPARAM)font, TRUE);
        w = CreateWindowExW(0, L"BUTTON", L"\u6d4f\u89c8\u2026", WS_CHILD | WS_VISIBLE | BS_PUSHBUTTON, 530, 228, 96, 26, hwnd, (HMENU)ID_BTN_BROWSE_CELESTE, NULL, NULL);
        SendMessageW(w, WM_SETFONT, (WPARAM)font, TRUE);

        w = CreateWindowExW(0, L"BUTTON", L"\u88c5\u5b8c\u7acb\u5373\u542f\u52a8", WS_CHILD | WS_VISIBLE | BS_AUTOCHECKBOX, 20, 266, 160, 22, hwnd, (HMENU)ID_CHK_LAUNCH, NULL, NULL);
        SendMessageW(w, WM_SETFONT, (WPARAM)font, TRUE);

        w = CreateWindowExW(0, L"STATIC", L"\u5c31\u7eea\u3002", WS_CHILD | WS_VISIBLE | SS_LEFT, 20, 302, 610, 26, hwnd, (HMENU)ID_STATUS, NULL, NULL);
        SendMessageW(w, WM_SETFONT, (WPARAM)font, TRUE);
        w = CreateWindowExW(0, PROGRESS_CLASSW, NULL, WS_CHILD | WS_VISIBLE, 20, 332, 606, 18, hwnd, (HMENU)ID_PROGRESS, NULL, NULL);
        SendMessageW(w, PBM_SETRANGE, 0, MAKELPARAM(0, 100));
        SendMessageW(w, PBM_SETPOS, 0, 0);

        w = CreateWindowExW(0, L"BUTTON", L"\u5f00\u59cb\u5b89\u88c5", WS_CHILD | WS_VISIBLE | BS_DEFPUSHBUTTON, 400, 368, 108, 32, hwnd, (HMENU)ID_BTN_INSTALL, NULL, NULL);
        SendMessageW(w, WM_SETFONT, (WPARAM)font, TRUE);
        w = CreateWindowExW(0, L"BUTTON", L"\u9000\u51fa", WS_CHILD | WS_VISIBLE | BS_PUSHBUTTON, 520, 368, 106, 32, hwnd, (HMENU)ID_BTN_CLOSE, NULL, NULL);
        SendMessageW(w, WM_SETFONT, (WPARAM)font, TRUE);

        wchar_t path[MAX_PATH];
        default_install_dir(path, MAX_PATH);
        SetDlgItemTextW(hwnd, ID_EDIT_DEST, path);
        if (detect_celeste(path, MAX_PATH)) SetDlgItemTextW(hwnd, ID_EDIT_CELESTE, path);
        CheckDlgButton(hwnd, ID_CHK_DESKTOP, BST_CHECKED);
        CheckDlgButton(hwnd, ID_CHK_START, BST_CHECKED);
        CheckDlgButton(hwnd, ID_CHK_MOD, BST_CHECKED);
        CheckDlgButton(hwnd, ID_CHK_LAUNCH, BST_CHECKED);
        return 0;
    }
    case WM_COMMAND: {
        int id = LOWORD(wp);
        if (id == ID_BTN_BROWSE_DEST) {
            browse_folder(hwnd, ID_EDIT_DEST, L"\u9009\u62e9\u5b89\u88c5\u76ee\u5f55");
        } else if (id == ID_BTN_BROWSE_CELESTE) {
            browse_folder(hwnd, ID_EDIT_CELESTE, L"\u9009\u62e9 Celeste \u5b89\u88c5\u76ee\u5f55\uff08\u542b Celeste.exe\uff09");
        } else if (id == ID_BTN_CLOSE) {
            DestroyWindow(hwnd);
        } else if (id == ID_BTN_INSTALL) {
            InstallOpts o;
            memset(&o, 0, sizeof(o));
            GetDlgItemTextW(hwnd, ID_EDIT_DEST, o.dest, MAX_PATH);
            GetDlgItemTextW(hwnd, ID_EDIT_CELESTE, o.celeste, MAX_PATH);
            o.desktop = IsDlgButtonChecked(hwnd, ID_CHK_DESKTOP) == BST_CHECKED;
            o.startmenu = IsDlgButtonChecked(hwnd, ID_CHK_START) == BST_CHECKED;
            o.install_mod = IsDlgButtonChecked(hwnd, ID_CHK_MOD) == BST_CHECKED;
            o.launch = IsDlgButtonChecked(hwnd, ID_CHK_LAUNCH) == BST_CHECKED;
            // trim trailing backslash
            size_t len = wcslen(o.dest);
            while (len > 3 && o.dest[len - 1] == L'\\') o.dest[--len] = 0;
            len = wcslen(o.celeste);
            while (len > 3 && o.celeste[len - 1] == L'\\') o.celeste[--len] = 0;
            if (o.dest[0] == 0) {
                MessageBoxW(hwnd, L"\u8bf7\u5148\u586b\u5199\u5b89\u88c5\u76ee\u5f55\u3002", APP_TITLE, MB_ICONWARNING | MB_OK);
                return 0;
            }
            if (o.install_mod && !check_celeste_dir(o.celeste)) {
                int r = MessageBoxW(hwnd, L"\u6ca1\u6709\u627e\u5230\u6709\u6548\u7684 Celeste \u5b89\u88c5\u76ee\u5f55\uff08\u9700\u5305\u542b Celeste.exe\uff09\u3002\r\n\r\n\u9009\u201c\u662f\u201d\u7ee7\u7eed\u5b89\u88c5\u672c\u8f6f\u4ef6\uff08mod \u4e0d\u5b89\u88c5\uff0c\u4e4b\u540e\u53ef\u628a\u5b89\u88c5\u76ee\u5f55\u4e0b\u7684 mod\\ClearCut.zip \u89e3\u538b\u5230 Celeste\\Mods\\ClearCut\uff09\uff0c\r\n\u9009\u201c\u5426\u201d\u8fd4\u56de\u4fee\u6539 Celeste \u8def\u5f84\u3002",
                                        APP_TITLE, MB_ICONQUESTION | MB_YESNO);
                if (r == IDNO) return 0;
                o.install_mod = FALSE;
            }
            EnableWindow(GetDlgItem(hwnd, ID_BTN_INSTALL), FALSE);
            SetWindowTextW(GetDlgItem(hwnd, ID_STATUS), L"\u6b63\u5728\u5b89\u88c5\u2026");
            UpdateWindow(hwnd);
            if (do_install(&o, hwnd, FALSE)) {
                wchar_t msg[1024];
                swprintf(msg, 1024, L"\u5b89\u88c5\u5b8c\u6210\uff01\n\n\u5b89\u88c5\u76ee\u5f55\uff1a%ls\n\n\u684c\u9762 / \u5f00\u59cb\u83dc\u5355\u5df2\u521b\u5efa \u201cCeleste Auto Run Cut desk\u201d \u5feb\u6377\u65b9\u5f0f\u3002\n\u63d0\u793a\uff1aOBS \u9700\u5f00\u542f WebSocket \u670d\u52a1\uff08\u5de5\u5177 \u2192 WebSocket \u670d\u52a1\u5668\u8bbe\u7f6e\uff09\u3002", o.dest);
                MessageBoxW(hwnd, msg, APP_TITLE, MB_ICONINFORMATION | MB_OK);
                if (o.launch) {
                    wchar_t exe[MAX_PATH];
                    join_path(exe, MAX_PATH, o.dest, L"CelesteAutoRunCutDesk.exe");
                    ShellExecuteW(NULL, L"open", exe, NULL, o.dest, SW_SHOWNORMAL);
                }
                DestroyWindow(hwnd);
            } else {
                EnableWindow(GetDlgItem(hwnd, ID_BTN_INSTALL), TRUE);
                wchar_t msg[1200];
                swprintf(msg, 1200, L"\u5b89\u88c5\u5931\u8d25\uff1a\n%ls", g_err);
                MessageBoxW(hwnd, msg, APP_TITLE, MB_ICONERROR | MB_OK);
            }
        }
        return 0;
    }
    case WM_CLOSE:
        DestroyWindow(hwnd);
        return 0;
    case WM_DESTROY:
        PostQuitMessage(0);
        return 0;
    }
    return DefWindowProcW(hwnd, msg, wp, lp);
}

static int run_silent(InstallOpts *o) {
    if (do_install(o, NULL, TRUE)) {
        if (o->launch && o->dest[0]) {
            wchar_t exe[MAX_PATH];
            join_path(exe, MAX_PATH, o->dest, L"CelesteAutoRunCutDesk.exe");
            ShellExecuteW(NULL, L"open", exe, NULL, o->dest, SW_SHOWNORMAL);
        }
        return 0;
    }
    return 1;
}

int WINAPI wWinMain(HINSTANCE hInst, HINSTANCE hPrev, LPWSTR lpCmdLine, int nCmdShow) {
    (void)hPrev;
    (void)lpCmdLine;
    (void)nCmdShow;
    SetProcessDPIAware();
    CoInitializeEx(NULL, COINIT_APARTMENTTHREADED);
    InitCommonControls();

    int argc = 0;
    LPWSTR *argv = CommandLineToArgvW(GetCommandLineW(), &argc);
    InstallOpts opts;
    memset(&opts, 0, sizeof(opts));
    BOOL silent = FALSE;
    BOOL no_shortcuts = FALSE;
    BOOL no_mod = FALSE;
    BOOL launch_flag = FALSE;
    BOOL launch_set = FALSE;
    for (int i = 1; i < argc; i++) {
        if (_wcsicmp(argv[i], L"--silent") == 0 || _wcsicmp(argv[i], L"/S") == 0) silent = TRUE;
        else if (_wcsicmp(argv[i], L"--dir") == 0 && i + 1 < argc) wcsncpy(opts.dest, argv[++i], MAX_PATH - 1);
        else if (_wcsicmp(argv[i], L"--celeste") == 0 && i + 1 < argc) wcsncpy(opts.celeste, argv[++i], MAX_PATH - 1);
        else if (_wcsicmp(argv[i], L"--no-shortcuts") == 0) no_shortcuts = TRUE;
        else if (_wcsicmp(argv[i], L"--no-mod") == 0) no_mod = TRUE;
        else if (_wcsicmp(argv[i], L"--launch") == 0) { launch_flag = TRUE; launch_set = TRUE; }
        else if (_wcsicmp(argv[i], L"--no-launch") == 0) { launch_flag = FALSE; launch_set = TRUE; }
    }
    if (silent) {
        if (!opts.dest[0]) default_install_dir(opts.dest, MAX_PATH);
        if (!opts.celeste[0]) detect_celeste(opts.celeste, MAX_PATH);
        opts.desktop = !no_shortcuts;
        opts.startmenu = !no_shortcuts;
        opts.install_mod = !no_mod && opts.celeste[0] != 0;
        opts.launch = launch_set ? launch_flag : FALSE;
        int rc = run_silent(&opts);
        if (argv) LocalFree(argv);
        CoUninitialize();
        return rc;
    }
    if (argv) LocalFree(argv);

    WNDCLASSEXW wc;
    memset(&wc, 0, sizeof(wc));
    wc.cbSize = sizeof(wc);
    wc.lpfnWndProc = WndProc;
    wc.hInstance = hInst;
    wc.hCursor = LoadCursorW(NULL, IDC_ARROW);
    wc.hbrBackground = (HBRUSH)(COLOR_BTNFACE + 1);
    wc.lpszClassName = L"CarutSetupWindow";
    RegisterClassExW(&wc);
    int w = 660, h = 450;
    int sx = (GetSystemMetrics(SM_CXSCREEN) - w) / 2;
    int sy = (GetSystemMetrics(SM_CYSCREEN) - h) / 2;
    HWND hwnd = CreateWindowExW(0, wc.lpszClassName, APP_TITLE,
                                WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
                                sx, sy, w, h, NULL, NULL, hInst, NULL);
    if (!hwnd) {
        CoUninitialize();
        return 1;
    }
    ShowWindow(hwnd, SW_SHOW);
    UpdateWindow(hwnd);
    MSG msg;
    while (GetMessageW(&msg, NULL, 0, 0) > 0) {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    CoUninitialize();
    return 0;
}
