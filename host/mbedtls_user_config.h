// Added to Mbed TLS's configuration by tools/build_net.sh: the console port's own, on both platforms, and locks. curl has
// one random number generator for every connection, and the game downloads on several threads.
#include "../third_party/mbedtls-xenon/configs/config-xsdk.h"
#define MBEDTLS_THREADING_C
#define MBEDTLS_THREADING_PTHREAD
