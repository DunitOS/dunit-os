#pragma once

#include <signal.h>
#include <stddef.h>
#include <sys/types.h>

#ifdef __cplusplus
extern "C" {
#endif

int runtime_posix_nonce(void *bytes, size_t count);
int runtime_posix_block_signal(sigset_t *original);
int runtime_posix_receive_signal(const sigset_t *original, pid_t expected_parent);

#ifdef __cplusplus
}
#endif
