#pragma once

// The date library includes this header on every Apple system. Its own version adds iOS support, which Bray doesn't
// need. On macOS the library uses only these target macros.
#include <TargetConditionals.h>
