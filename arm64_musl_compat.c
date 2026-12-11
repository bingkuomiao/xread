/*
 * aarch64 musl 符号兼容层（仅用于本地交叉编译，不进入产品）。
 *
 * sqlite3-sys 在 bundled 模式下引用了一组 glibc 风格的 64 位文件操作别名
 * 以及 __isoc23_strtol。musl 1.2.x 把这些 64 位别名合并进了普通版本
 * （aarch64 的 off_t 本身就是 64 位），也不提供 __isoc23_*。
 * 这里用等价别名补齐，使静态链接通过；运行时行为与普通版本完全一致。
 */
#include <sys/types.h>
#include <sys/stat.h>
#include <sys/mman.h>
#include <fcntl.h>
#include <unistd.h>
#include <stdlib.h>

int open64(const char *path, int flags, ...) {
    mode_t mode = 0;
    if (flags & O_CREAT) {
        __builtin_va_list ap;
        __builtin_va_start(ap, flags);
        mode = (__builtin_va_arg(ap, int));
        __builtin_va_end(ap);
    }
    return open(path, flags, mode);
}

int fcntl64(int fd, int cmd, ...) {
    void *arg = 0;
    __builtin_va_list ap;
    __builtin_va_start(ap, cmd);
    arg = __builtin_va_arg(ap, void *);
    __builtin_va_end(ap);
    return fcntl(fd, cmd, arg);
}

int stat64(const char *path, struct stat *buf) { return stat(path, buf); }
int fstat64(int fd, struct stat *buf) { return fstat(fd, buf); }
int lstat64(const char *path, struct stat *buf) { return lstat(path, buf); }
int ftruncate64(int fd, off_t len) { return ftruncate(fd, len); }
ssize_t pread64(int fd, void *buf, size_t n, off_t off) { return pread(fd, buf, n, off); }
ssize_t pwrite64(int fd, const void *buf, size_t n, off_t off) { return pwrite(fd, buf, n, off); }
void *mmap64(void *addr, size_t len, int prot, int flags, int fd, off_t off) {
    return mmap(addr, len, prot, flags, fd, off);
}
long __isoc23_strtol(const char *nptr, char **endptr, int base) {
    return strtol(nptr, endptr, base);
}
