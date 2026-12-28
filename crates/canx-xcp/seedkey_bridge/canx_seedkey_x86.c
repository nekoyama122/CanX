/*
 * Lightweight 32-bit Windows Seed&Key DLL bridge for CanX (64-bit host -> 32-bit XCP Seed&Key DLL).
 *
 * Supports standard ASAM / Vector / ETAS XCP Seed&Key exports:
 *   DWORD XCP_ComputeKeyFromSeed(BYTE resource, BYTE seedLen, BYTE* seedPtr, BYTE* keyLenPtr, BYTE* keyPtr)
 *   DWORD XCP_GetAvailablePrivileges(BYTE* available)
 *
 * Safely handles both __cdecl and __stdcall 32-bit DLLs by saving/restoring ESP around the indirect call.
 */
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static int hex_nibble(char c) {
    if (c >= '0' && c <= '9') return c - '0';
    if (c >= 'a' && c <= 'f') return c - 'a' + 10;
    if (c >= 'A' && c <= 'F') return c - 'A' + 10;
    return -1;
}

static int parse_hex(const char* hex, unsigned char* out, int max_len) {
    int len = (int)strlen(hex);
    if (len % 2 != 0 || (len / 2) > max_len) {
        return -1;
    }
    int n = 0;
    for (int i = 0; i < len; i += 2) {
        int hi = hex_nibble(hex[i]);
        int lo = hex_nibble(hex[i + 1]);
        if (hi < 0 || lo < 0) return -1;
        out[n++] = (unsigned char)((hi << 4) | lo);
    }
    return n;
}

static void print_json_escaped(const char* s) {
    putchar('"');
    for (; s && *s; ++s) {
        if (*s == '\\' || *s == '"') {
            putchar('\\');
            putchar(*s);
        } else if (*s == '\n') {
            fputs("\\n", stdout);
        } else if (*s == '\r') {
            fputs("\\r", stdout);
        } else {
            putchar(*s);
        }
    }
    putchar('"');
}

static FARPROC find_compute_proc(HMODULE hMod, const char** out_name) {
    const char* candidates[] = {
        "XCP_ComputeKeyFromSeed",
        "_XCP_ComputeKeyFromSeed@20",
        "ComputeKeyFromSeed",
        "_ComputeKeyFromSeed@20",
        NULL
    };
    for (int i = 0; candidates[i]; ++i) {
        FARPROC p = GetProcAddress(hMod, candidates[i]);
        if (p) {
            if (out_name) *out_name = candidates[i];
            return p;
        }
    }
    return NULL;
}

static FARPROC find_priv_proc(HMODULE hMod) {
    const char* candidates[] = {
        "XCP_GetAvailablePrivileges",
        "_XCP_GetAvailablePrivileges@4",
        "GetAvailablePrivileges",
        "_GetAvailablePrivileges@4",
        NULL
    };
    for (int i = 0; candidates[i]; ++i) {
        FARPROC p = GetProcAddress(hMod, candidates[i]);
        if (p) return p;
    }
    return NULL;
}

/* Calling-convention agnostic 5-arg call (supports both __cdecl and __stdcall on x86) */
static DWORD call_compute_safe(
    FARPROC fn,
    DWORD resource,
    DWORD seed_len,
    BYTE* seed_ptr,
    BYTE* key_len_ptr,
    BYTE* key_ptr
) {
    DWORD ret = 0xFFFFFFFF;
#if defined(_MSC_VER) && defined(_M_IX86)
    __asm {
        mov eax, esp
        push esi
        mov esi, esp
        push key_ptr
        push key_len_ptr
        push seed_ptr
        push seed_len
        push resource
        call fn
        mov ret, eax
        mov esp, esi
        pop esi
    }
#else
    typedef DWORD (__cdecl *fn_t)(BYTE, BYTE, BYTE*, BYTE*, BYTE*);
    ret = ((fn_t)fn)((BYTE)resource, (BYTE)seed_len, seed_ptr, key_len_ptr, key_ptr);
#endif
    return ret;
}

static DWORD call_priv_safe(FARPROC fn, BYTE* out_priv) {
    DWORD ret = 0xFFFFFFFF;
#if defined(_MSC_VER) && defined(_M_IX86)
    __asm {
        push esi
        mov esi, esp
        push out_priv
        call fn
        mov ret, eax
        mov esp, esi
        pop esi
    }
#else
    typedef DWORD (__cdecl *fn_t)(BYTE*);
    ret = ((fn_t)fn)(out_priv);
#endif
    return ret;
}

int main(int argc, char** argv) {
    if (argc < 3) {
        printf("{\"ok\":false,\"error\":\"Usage: --inspect <dll> | --compute <dll> <resource> <seed_hex>\"}\n");
        return 1;
    }

    const char* mode = argv[1];
    const char* dll_path = argv[2];

    HMODULE hMod = LoadLibraryExA(dll_path, NULL, LOAD_WITH_ALTERED_SEARCH_PATH);
    if (!hMod) {
        hMod = LoadLibraryA(dll_path);
    }
    if (!hMod) {
        DWORD err = GetLastError();
        printf("{\"ok\":false,\"error\":\"LoadLibrary failed (Win32 error %lu)\"}\n", (unsigned long)err);
        return 2;
    }

    const char* sym_name = NULL;
    FARPROC compute_fn = find_compute_proc(hMod, &sym_name);
    FARPROC priv_fn = find_priv_proc(hMod);

    BYTE priv = 0xFF;
    int has_priv = 0;
    if (priv_fn) {
        if (call_priv_safe(priv_fn, &priv) == 0) {
            has_priv = 1;
        }
    }

    if (strcmp(mode, "--inspect") == 0) {
        if (!compute_fn) {
            FreeLibrary(hMod);
            printf("{\"ok\":false,\"error\":\"Missing XCP_ComputeKeyFromSeed export\"}\n");
            return 3;
        }
        printf("{\"ok\":true,\"arch\":\"x86\",\"symbol\":");
        print_json_escaped(sym_name);
        if (has_priv) {
            printf(",\"privileges\":%u}\n", (unsigned)priv);
        } else {
            printf(",\"privileges\":null}\n");
        }
        FreeLibrary(hMod);
        return 0;
    }

    if (strcmp(mode, "--compute") == 0) {
        if (argc < 5) {
            FreeLibrary(hMod);
            printf("{\"ok\":false,\"error\":\"Missing resource or seed_hex\"}\n");
            return 1;
        }
        if (!compute_fn) {
            FreeLibrary(hMod);
            printf("{\"ok\":false,\"error\":\"Missing XCP_ComputeKeyFromSeed export\"}\n");
            return 3;
        }
        unsigned long resource = strtoul(argv[3], NULL, 0);
        unsigned char seed[256];
        int seed_len = parse_hex(argv[4], seed, 255);
        if (seed_len < 0) {
            FreeLibrary(hMod);
            printf("{\"ok\":false,\"error\":\"Invalid seed hex\"}\n");
            return 4;
        }
        unsigned char key[256];
        memset(key, 0, sizeof(key));
        BYTE key_len = 0xFF;
        DWORD rc = call_compute_safe(compute_fn, (DWORD)(resource & 0xFF), (DWORD)seed_len, seed, &key_len, key);
        FreeLibrary(hMod);
        if (rc != 0) {
            printf("{\"ok\":false,\"error\":\"XCP_ComputeKeyFromSeed returned error code %lu\"}\n", (unsigned long)rc);
            return 5;
        }
        printf("{\"ok\":true,\"key_hex\":\"");
        for (int i = 0; i < (int)key_len; ++i) {
            printf("%02X", key[i]);
        }
        printf("\"}\n");
        return 0;
    }

    FreeLibrary(hMod);
    printf("{\"ok\":false,\"error\":\"Unknown mode\"}\n");
    return 1;
}
