// The module's data segments, as game.c names them.
#include "data_name.h"
	.section .rodata
	.globl GAME_DATA
	.balign 16
GAME_DATA:
	.incbin GAME_DATA_FILE
// assets/cacert.pem, for when the one beside the program is missing.
	.globl BUILT_IN_CERTIFICATES
	.globl BUILT_IN_CERTIFICATES_END
	.balign 4
BUILT_IN_CERTIFICATES:
	.incbin CERTIFICATES_FILE
BUILT_IN_CERTIFICATES_END:
#ifdef __linux__
	.section .note.GNU-stack, "", %progbits
#endif
