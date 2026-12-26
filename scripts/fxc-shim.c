/*
 * Minimal fxc.exe shim using Windows' built-in d3dcompiler_47.dll.
 * Allows building gpui 0.2 release binaries with pre-compiled embedded HLSL
 * shaders (debug-assertions = false) without requiring the Windows SDK.
 *
 * Build: gcc -O2 scripts/fxc-shim.c -o target/fxc-shim.exe
 */
#include <windows.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct ID3DBlobVtbl {
    HRESULT (STDMETHODCALLTYPE *QueryInterface)(void*, const void*, void**);
    ULONG   (STDMETHODCALLTYPE *AddRef)(void*);
    ULONG   (STDMETHODCALLTYPE *Release)(void*);
    void*   (STDMETHODCALLTYPE *GetBufferPointer)(void*);
    SIZE_T  (STDMETHODCALLTYPE *GetBufferSize)(void*);
} ID3DBlobVtbl;

typedef struct ID3DBlob {
    ID3DBlobVtbl *lpVtbl;
} ID3DBlob;

typedef HRESULT (WINAPI *PFN_D3DCompileFromFile)(
    LPCWSTR pFileName,
    const void *pDefines,
    void *pInclude,
    LPCSTR pEntrypoint,
    LPCSTR pTarget,
    UINT Flags1,
    UINT Flags2,
    ID3DBlob **ppCode,
    ID3DBlob **ppErrorMsgs
);

#define D3D_COMPILE_STANDARD_FILE_INCLUDE ((void*)(UINT_PTR)1)
#define D3DCOMPILE_OPTIMIZATION_LEVEL3    (1 << 15)

int main(int argc, char **argv) {
    const char *target = NULL;
    const char *entry = NULL;
    const char *out_path = NULL;
    const char *var_name = NULL;
    const char *src_path = NULL;
    UINT flags = 0;

    for (int i = 1; i < argc; i++) {
        if (strcmp(argv[i], "/T") == 0 && i + 1 < argc) {
            target = argv[++i];
        } else if (strcmp(argv[i], "/E") == 0 && i + 1 < argc) {
            entry = argv[++i];
        } else if (strcmp(argv[i], "/Fh") == 0 && i + 1 < argc) {
            out_path = argv[++i];
        } else if (strcmp(argv[i], "/Vn") == 0 && i + 1 < argc) {
            var_name = argv[++i];
        } else if (strcmp(argv[i], "/O3") == 0) {
            flags |= D3DCOMPILE_OPTIMIZATION_LEVEL3;
        } else if (argv[i][0] != '/') {
            src_path = argv[i];
        }
    }

    if (!target || !entry || !out_path || !var_name || !src_path) {
        fprintf(stderr, "fxc-shim: missing required arguments\n");
        return 1;
    }

    HMODULE mod = LoadLibraryA("d3dcompiler_47.dll");
    if (!mod) {
        fprintf(stderr, "fxc-shim: failed to load d3dcompiler_47.dll\n");
        return 1;
    }

    PFN_D3DCompileFromFile fn = (PFN_D3DCompileFromFile)GetProcAddress(mod, "D3DCompileFromFile");
    if (!fn) {
        fprintf(stderr, "fxc-shim: D3DCompileFromFile not found\n");
        return 1;
    }

    int wlen = MultiByteToWideChar(CP_UTF8, 0, src_path, -1, NULL, 0);
    wchar_t *wsrc = (wchar_t*)malloc((size_t)wlen * sizeof(wchar_t));
    MultiByteToWideChar(CP_UTF8, 0, src_path, -1, wsrc, wlen);

    ID3DBlob *code = NULL;
    ID3DBlob *err = NULL;
    HRESULT hr = fn(wsrc, NULL, D3D_COMPILE_STANDARD_FILE_INCLUDE, entry, target, flags, 0, &code, &err);
    free(wsrc);

    if (FAILED(hr) || !code) {
        if (err) {
            fprintf(stderr, "%.*s\n",
                (int)err->lpVtbl->GetBufferSize(err),
                (const char*)err->lpVtbl->GetBufferPointer(err));
            err->lpVtbl->Release(err);
        } else {
            fprintf(stderr, "fxc-shim: D3DCompileFromFile failed (0x%08lx)\n", (unsigned long)hr);
        }
        return 1;
    }
    if (err) err->lpVtbl->Release(err);

    const unsigned char *bytes = (const unsigned char*)code->lpVtbl->GetBufferPointer(code);
    SIZE_T size = code->lpVtbl->GetBufferSize(code);

    FILE *f = fopen(out_path, "wb");
    if (!f) {
        fprintf(stderr, "fxc-shim: failed to open output %s\n", out_path);
        code->lpVtbl->Release(code);
        return 1;
    }

    fprintf(f, "const BYTE %s[] = {\n", var_name);
    for (SIZE_T i = 0; i < size; i++) {
        fprintf(f, "0x%02x%s", bytes[i], (i + 1 < size) ? "," : "");
        if ((i + 1) % 16 == 0) fputc('\n', f);
    }
    fprintf(f, "\n};\n");
    fclose(f);
    code->lpVtbl->Release(code);
    return 0;
}
