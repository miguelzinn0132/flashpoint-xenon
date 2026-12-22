// The module's data segments, as game.c names them.
#include "data_name.h"
	.section .rodata
	.globl GAME_DATA
	.balign 16
GAME_DATA:
	.incbin GAME_DATA_FILE
#ifdef __linux__
	.section .note.GNU-stack, "", %progbits
#endif
