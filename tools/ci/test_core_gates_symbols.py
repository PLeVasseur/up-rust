#!/usr/bin/env python3
# Copyright (c) 2026 Contributors to the Eclipse Foundation
# Licensed under the Apache License, Version 2.0. SPDX-License-Identifier: Apache-2.0
"""no-heap-symbols reads Mach-O and ELF `nm -u` names alike; no compiler or product tests."""
import unittest
from check_core_gates import c_name, heap_symbols

# One name of each kind the sub-check refuses, by C name.
HEAP = ("__rust_alloc", "__rust_alloc_zeroed", "__rust_dealloc", "__rust_realloc", "malloc", "calloc",
        "realloc", "free", "_Unwind_Resume", "__rust_panic_cleanup")
# C names that are not among them, though some contain one.
OTHER = ("memcpy", "freeaddrinfo", "_free", "Unwind_Resume", "xmalloc", "malloc_size", "__error",
         "clock_gettime", "__cxa_finalize")


def macho(name):
    """`nm -u` on a Mach-O image prints the symbol name only, with the C name's underscore."""
    return f"_{name}\n"


def elf(name, version="", kind="U"):
    """`nm -u` on an ELF image prints the kind and the name, perhaps with a version."""
    return f"                 {kind} {name}{version}\n"


class HeapSymbols(unittest.TestCase):
    def test_each_kind_is_found_by_its_c_name_on_both_formats(self):
        for name in HEAP:
            with self.subTest(name=name):
                self.assertEqual(heap_symbols(macho(name), macho=True), [name])
                self.assertEqual(heap_symbols(elf(name), macho=False), [name])
                self.assertEqual(heap_symbols(elf(name, "@GLIBC_2.17"), macho=False), [name])
                self.assertEqual(heap_symbols(elf(name, "@@GCC_3.0", kind="w"), macho=False), [name])

    def test_nothing_else_is_found_on_either_format(self):
        for name in OTHER:
            with self.subTest(name=name):
                self.assertEqual(heap_symbols(macho(name), macho=True), [])
                self.assertEqual(heap_symbols(elf(name), macho=False), [])
                self.assertEqual(heap_symbols(elf(name, "@GLIBC_2.17"), macho=False), [])

    def test_one_image_reads_the_same_on_both_formats(self):
        names = HEAP + OTHER
        self.assertEqual(heap_symbols("".join(map(macho, names)), macho=True),
                         heap_symbols("".join(elf(n, "@GLIBC_2.17") for n in names), macho=False))
        self.assertEqual(heap_symbols("".join(map(macho, names)), macho=True), list(HEAP))

    def test_a_mach_o_name_is_not_read_as_an_elf_name(self):
        # Before: a word-boundary search found nothing in `_malloc`, so macOS passed regardless.
        self.assertEqual(heap_symbols("_malloc\n", macho=True), ["malloc"])
        self.assertEqual(heap_symbols("_malloc\n", macho=False), [])
        self.assertEqual(c_name("_malloc", macho=True), "malloc")
        self.assertEqual(c_name("dyld_stub_binder", macho=True), "dyld_stub_binder")
        self.assertEqual(c_name("_Unwind_Resume", macho=False), "_Unwind_Resume")

    def test_observed_clean_images_reference_none(self):
        # nm -u of the panic_free image: macOS host and the Linux arm64 gate image.
        darwin = "___error\n_clock_gettime\n_clock_gettime_nsec_np\n_memcmp\n_memcpy\n" \
                 "_os_sync_wait_on_address_with_timeout\n_os_sync_wake_by_address_all\ndyld_stub_binder\n\n"
        linux = "".join(elf(n, v, k) for k, n, v in (
            ("w", "_ITM_deregisterTMCloneTable", ""), ("w", "__cxa_finalize", "@GLIBC_2.17"),
            ("U", "__errno_location", "@GLIBC_2.17"), ("w", "__gmon_start__", ""),
            ("U", "bcmp", "@GLIBC_2.17"), ("U", "memcpy", "@GLIBC_2.17"))) + "\n"
        self.assertEqual(heap_symbols(darwin, macho=True), [])
        self.assertEqual(heap_symbols(linux, macho=False), [])


if __name__ == "__main__":
    unittest.main()
