// Celeste Auto Run Cut desk - native Windows launcher (bundled with installer)
// Behavior: start OBS if needed -> start local backend (hidden) -> wait for health -> open browser.
// Keeps a small window so the user can reopen the page, open data folder, or stop the backend.
#define WIN32_LEAN_AND_MEAN
#define _WIN32_WINNT 0x0601
#include <winsock2.h>
#include <ws2tcpip.h>
#include <windows.h>
#include <shellapi.h>
#include <tlhelp32.h>
#include <stdio.h>
#include <stdlib.h>
#include <wchar.h>

#define PORT 8765
#define APP_TITLE L"Celeste Auto Run Cut desk \u00b7 \u851a\u84dd\u8dd1\u56fe\u81ea\u52a8\u526a\u8f91\u53f0"
#define ID_BTN_OPEN 101
#define ID_BTN_DATA 102
#define ID_BTN_STOP 103

static HWND g_hwnd = NULL;
static HANDLE g_backend = NULL;
static wchar_t g_root[MAX_PATH];

static BOOL file_exists_w(const wchar_t *p) {
    DWORD a = GetFileAttributesW(p);
    return a != INVALID_FILE_ATTRIBUTES && !(a & FILE_ATTRIBUTE_DIRECTORY);
}

static BOOL dir_exists_w(const wchar_t *p) {
    DWORD a = GetFileAttributesW(p);
    return a != INVALID_FILE_ATTRIBUTES && (a & FILE_ATTRIBUTE_DIRECTORY);
}

static void parent_dir(const wchar_t *path, wchar_t *out, size_t n) {
    wcsncpy(out, path, n - 1);
    out[n - 1] = 0;
    wchar_t *slash = wcsrchr(out, L'\\');
    if (slash) *slash = 0;
}

static void join_path(wchar_t *out, size_t n, const wchar_t *a, const wchar_t *b) {
    if (a[0] && b[0] && b[0] != L'\\')
        swprintf(out, n, L"%ls\\%ls", a, b);
    else
        swprintf(out, n, L"%ls%ls", a, b);
}

static BOOL health_ok(int port) {
    SOCKET s = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
    if (s == INVALID_SOCKET) return FALSE;
    u_long nb = 1;
    ioctlsocket(s, FIONBIO, &nb);
    struct sockaddr_in addr;
    memset(&addr, 0, sizeof(addr));
    addr.sin_family = AF_INET;
    addr.sin_port = htons((u_short)port);
    addr.sin_addr.s_addr = inet_addr("127.0.0.1");
    int r = connect(s, (struct sockaddr *)&addr, sizeof(addr));
    BOOL connected = FALSE;
    if (r == 0) {
        connected = TRUE;
    } else if (WSAGetLastError() == WSAEWOULDBLOCK) {
        fd_set wf, ef;
        FD_ZERO(&wf);
        FD_ZERO(&ef);
        FD_SET(s, &wf);
        FD_SET(s, &ef);
        struct timeval tv = {0, 400000};
        int sel = select(0, NULL, &wf, &ef, &tv);
        if (sel > 0 && FD_ISSET(s, &wf)) connected = TRUE;
    }
    BOOL ok = FALSE;
    if (connected) {
        const char *req = "GET /api/health HTTP/1.0\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n";
        send(s, req, (int)strlen(req), 0);
        fd_set rf;
        FD_ZERO(&rf);
        FD_SET(s, &rf);
        struct timeval tv2 = {0, 600000};
        if (select(0, &rf, NULL, NULL, &tv2) > 0) {
            char buf[512];
            int n = recv(s, buf, sizeof(buf) - 1, 0);
            if (n > 0) {
                buf[n] = 0;
                if (strstr(buf, "200") || strstr(buf, "\"ok\":true")) ok = TRUE;
            }
        }
    }
    closesocket(s);
    return ok;
}

static BOOL process_running_w(const wchar_t *exe_name) {
    HANDLE snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
    if (snap == INVALID_HANDLE_VALUE) return FALSE;
    PROCESSENTRY32W pe;
    pe.dwSize = sizeof(pe);
    BOOL found = FALSE;
    if (Process32FirstW(snap, &pe)) {
        do {
            if (_wcsicmp(pe.szExeFile, exe_name) == 0) {
                found = TRUE;
                break;
            }
        } while (Process32NextW(snap, &pe));
    }
    CloseHandle(snap);
    return found;
}

static BOOL find_obs_exe(wchar_t *out, size_t n) {
    wchar_t env[MAX_PATH];
    if (GetEnvironmentVariableW(L"OBS_EXE", env, MAX_PATH) > 0 && file_exists_w(env)) {
        wcsncpy(out, env, n - 1);
        out[n - 1] = 0;
        return TRUE;
    }
    const wchar_t *cands[] = {
        L"C:\\Program Files\\obs-studio\\bin\\64bit\\obs64.exe",
        L"C:\\Program Files (x86)\\obs-studio\\bin\\64bit\\obs64.exe",
        L"D:\\Steam\\steamapps\\common\\OBS Studio\\bin\\64bit\\obs64.exe",
        L"C:\\Program Files (x86)\\Steam\\steamapps\\common\\OBS Studio\\bin\\64bit\\obs64.exe",
        L"C:\\Program Files\\Steam\\steamapps\\common\\OBS Studio\\bin\\64bit\\obs64.exe",
        L"C:\\SteamLibrary\\steamapps\\common\\OBS Studio\\bin\\64bit\\obs64.exe",
        L"D:\\SteamLibrary\\steamapps\\common\\OBS Studio\\bin\\64bit\\obs64.exe"
    };
    for (size_t i = 0; i < sizeof(cands) / sizeof(cands[0]); i++) {
        if (file_exists_w(cands[i])) {
            wcsncpy(out, cands[i], n - 1);
            out[n - 1] = 0;
            return TRUE;
        }
    }
    return FALSE;
}

static HANDLE start_process_w(const wchar_t *exe, const wchar_t *args, const wchar_t *cwd, BOOL hidden) {
    wchar_t cmd[2048];
    if (args && args[0])
        swprintf(cmd, 2048, L"\"%ls\" %ls", exe, args);
    else
        swprintf(cmd, 2048, L"\"%ls\"", exe);
    STARTUPINFOW si;
    PROCESS_INFORMATION pi;
    memset(&si, 0, sizeof(si));
    memset(&pi, 0, sizeof(pi));
    si.cb = sizeof(si);
    DWORD flags = hidden ? CREATE_NO_WINDOW : 0;
    BOOL ok = CreateProcessW(exe, cmd, NULL, NULL, FALSE, flags, NULL, cwd, &si, &pi);
    if (!ok) return NULL;
    CloseHandle(pi.hThread);
    return pi.hProcess;
}

static void open_browser(void) {
    ShellExecuteW(NULL, L"open", L"http://127.0.0.1:8765/", NULL, NULL, SW_SHOWNORMAL);
}

static void open_data_dir(void) {
    wchar_t dir[MAX_PATH];
    join_path(dir, MAX_PATH, g_root, L"videos");
    CreateDirectoryW(g_root, NULL);
    if (!dir_exists_w(dir)) CreateDirectoryW(dir, NULL);
    ShellExecuteW(NULL, L"open", dir, NULL, NULL, SW_SHOWNORMAL);
}

static void stop_backend(void) {
    if (g_backend) {
        if (WaitForSingleObject(g_backend, 0) == WAIT_TIMEOUT)
            TerminateProcess(g_backend, 0);
        CloseHandle(g_backend);
        g_backend = NULL;
    }
}

static LRESULT CALLBACK WndProc(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp) {
    switch (msg) {
    case WM_CREATE: {
        HFONT font = CreateFontW(-15, 0, 0, 0, FW_NORMAL, FALSE, FALSE, FALSE, DEFAULT_CHARSET,
                                 OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY,
                                 DEFAULT_PITCH | FF_DONTCARE, L"Microsoft YaHei UI");
        HWND title = CreateWindowExW(0, L"STATIC", L"Celeste Auto Run Cut desk \u00b7 \u851a\u84dd\u8dd1\u56fe\u81ea\u52a8\u526a\u8f91\u53f0",
                                     WS_CHILD | WS_VISIBLE, 22, 18, 470, 26, hwnd, NULL, NULL, NULL);
        HWND st1 = CreateWindowExW(0, L"STATIC", L"\u63a7\u5236\u53f0\u5df2\u5728\u672c\u673a\u540e\u53f0\u8fd0\u884c\uff0c\u6d4f\u89c8\u5668\u5df2\u6253\u5f00\u3002\u5173\u95ed\u6b64\u7a97\u53e3\u4f1a\u505c\u6b62\u540e\u53f0\u670d\u52a1\u3002",
                                    WS_CHILD | WS_VISIBLE, 22, 56, 470, 24, hwnd, NULL, NULL, NULL);
        HWND st2 = CreateWindowExW(0, L"STATIC", L"\u63d0\u793a\uff1a\u9996\u6b21\u4f7f\u7528\u8bf7\u5148\u5728 OBS \u5f00\u542f WebSocket \u670d\u52a1\uff08\u5de5\u5177 \u2192 WebSocket \u670d\u52a1\u5668\u8bbe\u7f6e\uff09\uff1b\u8bbe\u7f6e\u91cc\u53ef\u786e\u8ba4\u89c6\u9891/\u8d26\u672c\u76ee\u5f55\u3002",
                                    WS_CHILD | WS_VISIBLE, 22, 82, 470, 24, hwnd, NULL, NULL, NULL);
        HWND b1 = CreateWindowExW(0, L"BUTTON", L"\u6253\u5f00\u63a7\u5236\u53f0\u7f51\u9875", WS_CHILD | WS_VISIBLE | BS_PUSHBUTTON,
                                  22, 126, 150, 32, hwnd, (HMENU)(INT_PTR)ID_BTN_OPEN, NULL, NULL);
        HWND b2 = CreateWindowExW(0, L"BUTTON", L"\u6253\u5f00\u89c6\u9891\u76ee\u5f55", WS_CHILD | WS_VISIBLE | BS_PUSHBUTTON,
                                  182, 126, 150, 32, hwnd, (HMENU)(INT_PTR)ID_BTN_DATA, NULL, NULL);
        HWND b3 = CreateWindowExW(0, L"BUTTON", L"\u505c\u6b62\u540e\u53f0\u5e76\u9000\u51fa", WS_CHILD | WS_VISIBLE | BS_PUSHBUTTON,
                                  342, 126, 150, 32, hwnd, (HMENU)(INT_PTR)ID_BTN_STOP, NULL, NULL);
        HWND all[] = {title, st1, st2, b1, b2, b3};
        for (int i = 0; i < 6; i++) SendMessageW(all[i], WM_SETFONT, (WPARAM)font, TRUE);
        return 0;
    }
    case WM_COMMAND: {
        int id = LOWORD(wp);
        if (id == ID_BTN_OPEN) open_browser();
        else if (id == ID_BTN_DATA) open_data_dir();
        else if (id == ID_BTN_STOP) DestroyWindow(hwnd);
        return 0;
    }
    case WM_CLOSE:
        DestroyWindow(hwnd);
        return 0;
    case WM_DESTROY:
        stop_backend();
        PostQuitMessage(0);
        return 0;
    }
    return DefWindowProcW(hwnd, msg, wp, lp);
}

static void show_error(const wchar_t *text) {
    MessageBoxW(NULL, text, APP_TITLE, MB_ICONERROR | MB_OK);
}

int WINAPI wWinMain(HINSTANCE hInst, HINSTANCE hPrev, LPWSTR lpCmdLine, int nCmdShow) {
    (void)hPrev;
    (void)lpCmdLine;
    (void)nCmdShow;
    SetProcessDPIAware();
    BOOL test_mode = FALSE;
    {
        int argc = 0;
        LPWSTR *argv = CommandLineToArgvW(GetCommandLineW(), &argc);
        for (int i = 1; i < argc; i++) {
            if (_wcsicmp(argv[i], L"--test") == 0) test_mode = TRUE;
        }
        if (argv) LocalFree(argv);
    }
    WSADATA wsa;
    if (WSAStartup(MAKEWORD(2, 2), &wsa) != 0) {
        show_error(L"网络组件初始化失败（WSAStartup）。");
        return 1;
    }

    wchar_t self[MAX_PATH];
    GetModuleFileNameW(NULL, self, MAX_PATH);
    parent_dir(self, g_root, MAX_PATH);

    wchar_t backend[MAX_PATH], backend_dir[MAX_PATH], backend_alt[MAX_PATH];
    join_path(backend, MAX_PATH, g_root, L"app\\backend\\clearcut-console.exe");
    if (!file_exists_w(backend)) {
        join_path(backend_alt, MAX_PATH, g_root, L"app\\backend\\target\\release\\clearcut-console.exe");
        if (file_exists_w(backend_alt)) {
            wcsncpy(backend, backend_alt, MAX_PATH - 1);
            backend[MAX_PATH - 1] = 0;
        }
    }
    if (!file_exists_w(backend)) {
        wchar_t msg[1024];
        swprintf(msg, 1024, L"\u627e\u4e0d\u5230\u540e\u53f0\u7a0b\u5e8f\uff1a\n%ls\n\n\u8bf7\u91cd\u65b0\u5b89\u88c5 Celeste Auto Run Cut desk\u3002", backend);
        show_error(msg);
        WSACleanup();
        return 1;
    }
    parent_dir(backend, backend_dir, MAX_PATH);

    // 已有实例在运行：直接打开网页即可
    if (health_ok(PORT)) {
        if (!test_mode) open_browser();
        WSACleanup();
        return 0;
    }

    // 让后台/剪辑脚本优先使用安装包附带的 Python 与软件目录
    SetEnvironmentVariableW(L"CELESTECUT_ROOT", g_root);
    wchar_t py[MAX_PATH];
    join_path(py, MAX_PATH, g_root, L"tools\\python\\python.exe");
    if (file_exists_w(py)) SetEnvironmentVariableW(L"CELESTECUT_PYTHON", py);

    // OBS 未运行则尝试常见位置拉起
    if (!test_mode && !process_running_w(L"obs64.exe")) {
        wchar_t obs[MAX_PATH];
        if (find_obs_exe(obs, MAX_PATH)) {
            start_process_w(obs, L"--minimize-to-tray", NULL, FALSE);
            Sleep(700);
        }
    }

    // 启动后台（隐藏窗口）
    g_backend = start_process_w(backend, L"--port 8765", backend_dir, TRUE);
    if (!g_backend) {
        wchar_t msg[1024];
        swprintf(msg, 1024, L"\u540e\u53f0\u7a0b\u5e8f\u542f\u52a8\u5931\u8d25\uff1a\n%ls", backend);
        show_error(msg);
        WSACleanup();
        return 1;
    }

    BOOL ready = FALSE;
    for (int i = 0; i < 120; i++) {
        if (health_ok(PORT)) {
            ready = TRUE;
            break;
        }
        if (WaitForSingleObject(g_backend, 0) == WAIT_OBJECT_0) break;
        Sleep(250);
    }
    if (!ready) {
        stop_backend();
        show_error(L"\u670d\u52a1\u542f\u52a8\u8d85\u65f6\uff08\u672a\u80fd\u8fde\u4e0a http://127.0.0.1:8765\uff09\u3002\n\n\u8bf7\u68c0\u67e5\uff1a\n1) 8765 \u7aef\u53e3\u662f\u5426\u88ab\u5360\u7528\uff1b\n2) app\\backend\\obs.json \u662f\u5426\u683c\u5f0f\u6b63\u786e\uff1b\n3) videos\\_logs\\backend.log\u3002");
        WSACleanup();
        return 1;
    }

    if (test_mode) {
        stop_backend();
        WSACleanup();
        return 0;
    }
    open_browser();

    // 小型控制窗口：可重开网页 / 打开数据目录 / 停止后台退出
    WNDCLASSEXW wc;
    memset(&wc, 0, sizeof(wc));
    wc.cbSize = sizeof(wc);
    wc.lpfnWndProc = WndProc;
    wc.hInstance = hInst;
    wc.hCursor = LoadCursorW(NULL, IDC_ARROW);
    wc.hbrBackground = (HBRUSH)(COLOR_BTNFACE + 1);
    wc.lpszClassName = L"CarutLauncherWindow";
    RegisterClassExW(&wc);
    int w = 530, h = 230;
    int sx = (GetSystemMetrics(SM_CXSCREEN) - w) / 2;
    int sy = (GetSystemMetrics(SM_CYSCREEN) - h) / 2;
    g_hwnd = CreateWindowExW(0, wc.lpszClassName, APP_TITLE, WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
                             sx, sy, w, h, NULL, NULL, hInst, NULL);
    if (g_hwnd) {
        ShowWindow(g_hwnd, SW_SHOW);
        UpdateWindow(g_hwnd);
        MSG msg;
        while (GetMessageW(&msg, NULL, 0, 0) > 0) {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    } else {
        stop_backend();
    }
    WSACleanup();
    return 0;
}
