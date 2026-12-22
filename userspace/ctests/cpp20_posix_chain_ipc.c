#define _GNU_SOURCE
#include <dunit/syscall.h>
#include <unistd.h>

#include "cpp20_posix_chain_ipc.h"

long chain_send(uint32_t pid, const void *message, size_t size)
{
    return syscall(SYS_SEND_MESSAGE, (long)pid, (long)(uintptr_t)message, (long)size, 0L, 0L, 0L);
}

long chain_receive(void *message, size_t size, uint32_t *sender)
{
    return syscall(SYS_RECEIVE_MESSAGE_FROM, (long)(uintptr_t)message, (long)size,
                   (long)(uintptr_t)sender, 0L, 0L, 0L);
}

long chain_send_fd(uint32_t pid, uint32_t fd, const void *message, size_t size)
{
    return syscall(SYS_IPC_SEND_FD, (long)pid, (long)(uintptr_t)&fd, 1L,
                   (long)(uintptr_t)message, (long)size, 0L);
}

long chain_receive_fd(void *message, size_t size, uint32_t *sender,
                      uint32_t *fd, uint32_t *count)
{
    // Match the native IPC_FD_CLOEXEC flag; the generated ABI header provides
    // syscall numbers but does not publish this flag for C clients.
    const long ipc_fd_cloexec = 1;
    return syscall(SYS_IPC_RECEIVE_FD, (long)(uintptr_t)message, (long)size,
                   (long)(uintptr_t)sender, (long)(uintptr_t)fd, (long)(uintptr_t)count,
                   ipc_fd_cloexec);
}

long chain_wait(void)
{
    return syscall(SYS_WAIT_EVENT, 5000L, 0L, 0L, 0L, 0L, 0L);
}
