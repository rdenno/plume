// SPDX-License-Identifier: BSD-2-Clause
// Copyright © 2021 Billy Laws

#include <array>
#include <cstdio>
#include <cstdlib>
#include <errno.h>
#include <dlfcn.h>
#include <unistd.h>
#include <fcntl.h>
#include <android/dlext.h>
#include <android/log.h>
#include <android/api-level.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <elf.h>
#include <cstring>
#include <cstdint>
#include "elf_soname_patcher.h"
#include "android_linker_ns.h"

using loader_android_create_namespace_t = android_namespace_t *(*)(const char *, const char *, const char *, uint64_t, const char *, android_namespace_t *, const void *);
static loader_android_create_namespace_t loader_android_create_namespace;

static bool lib_loaded;


/* Public API */
bool linkernsbypass_load_status() {
    return lib_loaded;
}

struct android_namespace_t *android_create_namespace(const char *name,
                                                     const char *ld_library_path,
                                                     const char *default_library_path,
                                                     uint64_t type,
                                                     const char *permitted_when_isolated_path,
                                                     android_namespace_t *parent_namespace) {
    auto caller{__builtin_return_address(0)};
    return loader_android_create_namespace(name, ld_library_path, default_library_path, type,
                                           permitted_when_isolated_path, parent_namespace, caller);
}

struct android_namespace_t *android_create_namespace_escape(const char *name,
                                                            const char *ld_library_path,
                                                            const char *default_library_path,
                                                            uint64_t type,
                                                            const char *permitted_when_isolated_path,
                                                            android_namespace_t *parent_namespace) {
    auto caller{reinterpret_cast<void *>(&dlopen)};
    return loader_android_create_namespace(name, ld_library_path, default_library_path, type,
                                           permitted_when_isolated_path, parent_namespace, caller);
}

android_get_exported_namespace_t android_get_exported_namespace;

android_link_namespaces_all_libs_t android_link_namespaces_all_libs;

android_link_namespaces_t android_link_namespaces;

bool linkernsbypass_link_namespace_to_default_all_libs(android_namespace_t *to) {
    // Creating a shared namespace with the default parent will give a copy of the default namespace that we can actually access
    // This is needed since there is no way to access a direct handle to the default namespace as it's not exported
    static auto defaultNs{android_create_namespace_escape("default_copy", nullptr, nullptr, ANDROID_NAMESPACE_TYPE_SHARED, nullptr, nullptr)};
    return android_link_namespaces_all_libs(to, defaultNs);
}

void *linkernsbypass_namespace_dlopen(const char *filename, int flags, android_namespace_t *ns) {
    android_dlextinfo extInfo{
        .flags = ANDROID_DLEXT_USE_NAMESPACE,
        .library_namespace = ns
    };

    return android_dlopen_ext(filename, flags, &extInfo);
}

#ifndef __NR_memfd_create
    #if defined(__aarch64__)
        #define __NR_memfd_create 279
    #else
        #error Unsupported target architecture!
    #endif
#endif

void *linkernsbypass_namespace_dlopen_unique(const char *libPath, const char *libTargetDir, int flags, android_namespace_t *ns) {
    static std::array<char, PATH_MAX> PathBuf{};

    // Used as a unique ID for overwriting soname and creating target lib files
    static uint16_t TargetId{};

    int libTargetFd{[&] () {
        if (libTargetDir) {
            snprintf(PathBuf.data(), PathBuf.size(), "%s/%d_patched.so", libTargetDir, TargetId);
            return open(PathBuf.data(), O_CREAT | O_RDWR, S_IRUSR | S_IWUSR);
        } else {
            // If memfd isn't supported errno will contain ENOSYS after calling
            errno = 0;
            int fd{static_cast<int>(syscall(__NR_memfd_create, libPath, 0))};
            if (errno == ENOSYS || fd < 0)
                return -1;
            else
                return fd;
        }
    }()};
    if (libTargetFd == -1)
        return nullptr;

    // Partially overwrite soname with 3 digits (replacing lib...) with to make sure a cached so isn't loaded
    std::array<char, 3> sonameOverwrite{};
    snprintf(sonameOverwrite.data(), sonameOverwrite.size(), "%03u", TargetId++);

    if (!elf_soname_patch(libPath, libTargetFd, sonameOverwrite.data()))
        return nullptr;

    // Load our patched library into the hook namespace
    android_dlextinfo hookExtInfo{
        .flags = ANDROID_DLEXT_USE_NAMESPACE | ANDROID_DLEXT_USE_LIBRARY_FD,
        .library_fd = libTargetFd,
        .library_namespace = ns
    };

    // Make a path that looks about right
    snprintf(PathBuf.data(), PathBuf.size(), "/proc/self/fd/%d", libTargetFd);

    return android_dlopen_ext(PathBuf.data(), flags, &hookExtInfo);
}


/* Private */

// Plume: the address of a symbol the dynamic linker (linker64) exports, read from its ELF file:
// the linker is found in /proc/self/maps and its .dynsym/.symtab are searched.
static void *find_linker_symbol(const char *wanted) {
    uintptr_t base{};
    char path[256]{};
    if (FILE *maps{fopen("/proc/self/maps", "re")}) {
        char line[768];
        while (fgets(line, sizeof(line), maps)) {
            unsigned long start{}, offset{};
            char name[256]{};
            if (sscanf(line, "%lx-%*s %*s %lx %*s %*s %255s", &start, &offset, name) != 3)
                continue;
            size_t n{strlen(name)};
            if (offset == 0 && n >= 9 && strcmp(name + n - 9, "/linker64") == 0) {
                base = start;
                strncpy(path, name, sizeof(path) - 1);
                break;
            }
        }
        fclose(maps);
    }
    if (!base)
        return nullptr;

    int fd{open(path, O_RDONLY | O_CLOEXEC)};
    if (fd < 0)
        return nullptr;
    struct stat st{};
    void *map{MAP_FAILED};
    if (fstat(fd, &st) == 0 && st.st_size > static_cast<off_t>(sizeof(Elf64_Ehdr)))
        map = mmap(nullptr, static_cast<size_t>(st.st_size), PROT_READ, MAP_PRIVATE, fd, 0);
    close(fd);
    if (map == MAP_FAILED)
        return nullptr;

    void *found{};
    auto file{static_cast<const uint8_t *>(map)};
    size_t size{static_cast<size_t>(st.st_size)};
    auto eh{reinterpret_cast<const Elf64_Ehdr *>(file)};
    auto inside{[&](uint64_t off, uint64_t len) { return off <= size && len <= size - off; }};
    if (memcmp(eh->e_ident, ELFMAG, SELFMAG) == 0 && eh->e_ident[EI_CLASS] == ELFCLASS64 &&
        inside(eh->e_phoff, uint64_t{eh->e_phnum} * sizeof(Elf64_Phdr)) &&
        inside(eh->e_shoff, uint64_t{eh->e_shnum} * sizeof(Elf64_Shdr))) {
        // The mapping at file offset 0 starts at the lowest PT_LOAD address.
        auto ph{reinterpret_cast<const Elf64_Phdr *>(file + eh->e_phoff)};
        uint64_t minVaddr{UINT64_MAX};
        for (int i{}; i < eh->e_phnum; i++)
            if (ph[i].p_type == PT_LOAD && ph[i].p_vaddr < minVaddr)
                minVaddr = ph[i].p_vaddr;
        uint64_t bias{base - (minVaddr & ~static_cast<uint64_t>(getpagesize() - 1))};

        auto sh{reinterpret_cast<const Elf64_Shdr *>(file + eh->e_shoff)};
        for (int i{}; i < eh->e_shnum && !found; i++) {
            if ((sh[i].sh_type != SHT_DYNSYM && sh[i].sh_type != SHT_SYMTAB) || sh[i].sh_link >= eh->e_shnum)
                continue;
            const Elf64_Shdr &strs{sh[sh[i].sh_link]};
            if (!inside(sh[i].sh_offset, sh[i].sh_size) || !inside(strs.sh_offset, strs.sh_size))
                continue;
            auto syms{reinterpret_cast<const Elf64_Sym *>(file + sh[i].sh_offset)};
            auto names{reinterpret_cast<const char *>(file + strs.sh_offset)};
            for (size_t j{}; j < sh[i].sh_size / sizeof(Elf64_Sym); j++) {
                const Elf64_Sym &sym{syms[j]};
                if (sym.st_value == 0 || sym.st_name >= strs.sh_size || ELF64_ST_TYPE(sym.st_info) != STT_FUNC)
                    continue;
                const char *name{names + sym.st_name};
                if (strnlen(name, strs.sh_size - sym.st_name) < strs.sh_size - sym.st_name && strcmp(name, wanted) == 0) {
                    found = reinterpret_cast<void *>(bias + sym.st_value);
                    break;
                }
            }
        }
    }
    munmap(map, size);
    return found;
}

__attribute__((constructor)) static void resolve_linker_symbols() {
    using loader_dlopen_t = void *(*)(const char *, int, const void *);

    if (android_get_device_api_level() < 28)
        return;

    // Plume: look __loader_dlopen up in the dynamic linker's symbol table. Upstream walked
    // dlopen's machine code for its first BL instruction, which on Android 17 lands somewhere
    // else and crashes the process (SIGILL) as soon as this library is loaded.
    auto loader_dlopen{reinterpret_cast<loader_dlopen_t>(find_linker_symbol("__loader_dlopen"))};
    if (!loader_dlopen)
        return;

    // Plume: upstream called mprotect(PROT_WRITE | PROT_READ | PROT_EXEC) here on the page of
    // &loader_dlopen, which is this local variable's stack page, to drop BTI from the function.
    // Android refuses an executable stack (SELinux execstack), and an exported entry point found
    // by its symbol already carries the BTI landing pad, so that call is gone.

    // Passing dlopen as a caller address tricks the linker into using the internal unrestricted namespace letting us access libraries that are normally forbidden in the classloader namespace imposed on apps
    auto ldHandle{loader_dlopen("ld-android.so", RTLD_LAZY, reinterpret_cast<void *>(&dlopen))};
    if (!ldHandle)
        return;

    android_link_namespaces_all_libs = reinterpret_cast<android_link_namespaces_all_libs_t>(dlsym(ldHandle, "__loader_android_link_namespaces_all_libs"));
    if (!android_link_namespaces_all_libs)
        return;

    android_link_namespaces = reinterpret_cast<android_link_namespaces_t>(dlsym(ldHandle, "__loader_android_link_namespaces"));
    if (!android_link_namespaces)
        return;

    auto libdlAndroidHandle{loader_dlopen("libdl_android.so", RTLD_LAZY, reinterpret_cast<void *>(&dlopen))};
    if (!libdlAndroidHandle)
        return;

    loader_android_create_namespace = reinterpret_cast<loader_android_create_namespace_t>(dlsym(libdlAndroidHandle, "__loader_android_create_namespace"));
    if (!loader_android_create_namespace)
        return;

    android_get_exported_namespace = reinterpret_cast<android_get_exported_namespace_t>(dlsym(libdlAndroidHandle, "__loader_android_get_exported_namespace"));
    if (!android_get_exported_namespace)
        return;

    // Lib is now safe to use
    lib_loaded = true;
}
