#ifndef DUNIT_CPP20_POSIX_CHAIN_IPC_H
#define DUNIT_CPP20_POSIX_CHAIN_IPC_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

long chain_send(uint32_t pid, const void *message, size_t size);
long chain_receive(void *message, size_t size, uint32_t *sender);
long chain_send_fd(uint32_t pid, uint32_t fd, const void *message, size_t size);
long chain_receive_fd(void *message, size_t size, uint32_t *sender,
                      uint32_t *fd, uint32_t *count);
long chain_wait(void);

#ifdef __cplusplus
}
#endif

#endif
