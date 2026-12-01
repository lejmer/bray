#ifndef BRAY_LLD_COMPRESSION_H
#define BRAY_LLD_COMPRESSION_H

// Replaces LLVM's private configuration header in the Support sources that use zlib and zstd.
// The official Windows LLVM package enables both libraries but does not ship them, so the
// Windows linker rebuilds these sources with compression disabled.

#include "llvm/Config/llvm-config.h"

#undef LLVM_ENABLE_ZLIB
#define LLVM_ENABLE_ZLIB 0

#undef LLVM_ENABLE_ZSTD
#define LLVM_ENABLE_ZSTD 0

#endif
