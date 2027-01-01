#include <errno.h>
#include <linux/netlink.h>
#include <stdint.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>

int big45_boot_nanoseconds(uint64_t *nanos) {
    struct timespec time;
    if (clock_gettime(CLOCK_BOOTTIME, &time) == -1)
        return -1;
    *nanos = (uint64_t)time.tv_sec * UINT64_C(1000000000) + (uint64_t)time.tv_nsec;
    return 0;
}

int big45_usb_open(void) {
    int fd = socket(AF_NETLINK, SOCK_DGRAM | SOCK_CLOEXEC | SOCK_NONBLOCK,
                    NETLINK_KOBJECT_UEVENT);
    if (fd == -1)
        return -1;
    struct sockaddr_nl address = {.nl_family = AF_NETLINK, .nl_groups = 1};
    if (bind(fd, (struct sockaddr *)&address, sizeof(address)) == -1) {
        int saved = errno;
        close(fd);
        errno = saved;
        return -1;
    }
    return fd;
}

int big45_usb_receive(int fd, char *buffer, int capacity) {
    struct sockaddr_nl address;
    socklen_t size = sizeof(address);
    ssize_t length = recvfrom(fd, buffer, capacity, MSG_TRUNC,
                              (struct sockaddr *)&address, &size);
    if (length < 0)
        return -1;
    if (size != sizeof(address) || address.nl_family != AF_NETLINK || address.nl_pid != 0)
        return 0;
    if (length > capacity) {
        errno = EMSGSIZE;
        return -1;
    }
    return (int)length;
}
