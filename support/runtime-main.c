// A relocatable CPython entry point. Resolve only our own stdlib and wheels.
// Ignore user site, PYTHON* and .pth files, and never write into the signed app.
#include <Python.h>
#include <mach-o/dyld.h>
#include <limits.h>

static void check(PyStatus status) {
    if (PyStatus_Exception(status)) Py_ExitStatusException(status);
}

int main(int argc, char **argv) {
    char path[PATH_MAX], home[PATH_MAX];
    uint32_t size = sizeof(path);
    if (_NSGetExecutablePath(path, &size) || !realpath(path, home)) return 1;
    char *name = strrchr(home, '/');
    if (!name) return 1;
    int speaker = !strcmp(name + 1, "speaker-python3");
    *name = 0;
    char *bin = strrchr(home, '/');
    if (!bin) return 1;
    *bin = 0;
    // Rust launches with env_clear(). Keep Korean IPC and paths UTF-8 even
    // when no locale is inherited from the desktop.
    PyPreConfig preconfig;
    PyPreConfig_InitIsolatedConfig(&preconfig);
    preconfig.utf8_mode = 1;
    check(Py_PreInitialize(&preconfig));
    PyConfig config;
    PyConfig_InitIsolatedConfig(&config);
    config.parse_argv = 1;
    config.site_import = config.write_bytecode = 0;
    check(PyConfig_SetBytesArgv(&config, argc, argv));
    check(PyConfig_SetBytesString(&config, &config.home, home));
    config.module_search_paths_set = 1;
    const char *paths[] = {"lib/python3.12", "lib/python3.12/lib-dynload",
                           speaker ? "speaker" : "packages"};
    for (size_t i = 0; i < 3; i++) {
        if (snprintf(path, sizeof(path), "%s/%s", home, paths[i]) >= sizeof(path)) return 1;
        wchar_t *wide = Py_DecodeLocale(path, NULL);
        if (!wide) return 1;
        check(PyWideStringList_Append(&config.module_search_paths, wide));
        PyMem_RawFree(wide);
    }
    check(Py_InitializeFromConfig(&config));
    PyConfig_Clear(&config);
    return Py_RunMain();
}
