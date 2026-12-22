// Put before each of the translated code's files (-include). The memory stays where it was put at the start, so its
// address is declared constant here: the compiler then keeps it in a register, where w2c2's own mem->data is read again
// after every store. tools/build.sh gen makes the w2c2_base.h that uses it.
#pragma once
extern unsigned char *const game_base;
#define GAME_BASE ((unsigned char *)game_base)
