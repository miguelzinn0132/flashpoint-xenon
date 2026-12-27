// The part of WASI preview 1 the game imports, over POSIX files.
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

#include "host.h"

enum { E_OK, E_ACCES = 2, E_AGAIN = 6, E_BADF = 8, E_BUSY = 10, E_EXIST = 20, E_INVAL = 28, E_IO = 29, E_ISDIR = 31,
	E_MFILE = 33, E_NAMETOOLONG = 37, E_NOENT = 44, E_NOMEM = 48, E_NOSPC = 51, E_NOTDIR = 54, E_NOTEMPTY = 55,
	E_NOTSUP = 58 };
enum { TYPE_CHARACTERS = 2, TYPE_DIRECTORY = 3, TYPE_FILE = 4 };
enum { MAX_FILES = 256, ROOT = 3, MAX_PATH = 512 };

typedef struct {
	bool used, directory;
	int fd;
	uint16_t flags;
	char *path;      // a folder's, below the root
	char **names;    // a folder's entries, read when first listed
	uint8_t *types;
	uint32_t count;
} File;
static File files[MAX_FILES];
static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static const char *root;
static const char *const *arguments, *const *environment;

void wasi_init(const char *folder, const char *const *args, const char *const *env) {
	root = folder, arguments = args, environment = env;
	for (int i = 0; i < 3; i++) files[i] = (File){.used = true, .fd = i};
	files[ROOT] = (File){.used = true, .directory = true, .fd = -1, .path = strdup("")};
}

const char *wasi_root(void) { return root ? root : "."; }

static U32 failed(void) {
	switch (errno) {
	case EACCES: case EPERM: case EROFS: return E_ACCES;
	case EAGAIN: return E_AGAIN;
	case EBADF: return E_BADF;
	case EBUSY: return E_BUSY;
	case EEXIST: return E_EXIST;
	case EINVAL: return E_INVAL;
	case EISDIR: return E_ISDIR;
	case EMFILE: case ENFILE: return E_MFILE;
	case ENAMETOOLONG: return E_NAMETOOLONG;
	case ENOENT: return E_NOENT;
	case ENOMEM: return E_NOMEM;
	case ENOSPC: return E_NOSPC;
	case ENOTDIR: return E_NOTDIR;
	case ENOTEMPTY: return E_NOTEMPTY;
	default: return E_IO;
	}
}

static File *file_at(U32 fd) { return fd < MAX_FILES && files[fd].used ? &files[fd] : NULL; }

// A path below a folder, "." and ".." worked out, so nothing reaches above the root.
static U32 path_at(U32 fd, U32 p, U32 bytes, char below[MAX_PATH], char full[MAX_PATH]) {
	File *f = file_at(fd);
	if (!f || !f->directory) return E_BADF;
	char joined[MAX_PATH];
	if (strlen(f->path) + bytes + 2 > MAX_PATH || strlen(root) + strlen(f->path) + bytes + 3 > MAX_PATH) return E_NAMETOOLONG;
	snprintf(joined, MAX_PATH, "%s/%.*s", f->path, (int)bytes, (const char *)at(p));
	size_t n = 0;
	char *rest = NULL;
	for (char *part = strtok_r(joined, "/", &rest); part; part = strtok_r(NULL, "/", &rest)) {
		if (!strcmp(part, ".")) continue;
		if (!strcmp(part, "..")) {
			while (n && below[--n] != '/') {}
			continue;
		}
		if (n) below[n++] = '/';
		memcpy(below + n, part, strlen(part));
		n += strlen(part);
	}
	below[n] = 0;
	snprintf(full, MAX_PATH, "%s/%s", root, below);
	return E_OK;
}

static void put_stat(U32 p, const struct stat *s) {
	memset(at(p), 0, 64);
	wr64(p + 8, s->st_ino);
	*(uint8_t *)at(p + 16) = S_ISDIR(s->st_mode) ? TYPE_DIRECTORY : S_ISREG(s->st_mode) ? TYPE_FILE : TYPE_CHARACTERS;
	wr64(p + 24, 1);
	wr64(p + 32, (uint64_t)s->st_size);
	wr64(p + 40, (uint64_t)s->st_atime * 1000000000);
	wr64(p + 48, (uint64_t)s->st_mtime * 1000000000);
	wr64(p + 56, (uint64_t)s->st_ctime * 1000000000);
}

static U32 list_sizes(const char *const *list, U32 count_at, U32 bytes_at) {
	U32 count = 0, bytes = 0;
	for (; list[count]; count++) bytes += strlen(list[count]) + 1;
	wr32(count_at, count);
	wr32(bytes_at, bytes);
	return E_OK;
}
static U32 list_get(const char *const *list, U32 pointers, U32 bytes) {
	for (U32 i = 0; list[i]; i++) {
		size_t n = strlen(list[i]) + 1;
		wr32(pointers + 4 * i, bytes);
		memcpy(at(bytes), list[i], n);
		bytes += n;
	}
	return E_OK;
}
U32 import_args_sizes_get(wasmModuleInstance *i, U32 count, U32 bytes) { (void)i; return list_sizes(arguments, count, bytes); }
U32 import_args_get(wasmModuleInstance *i, U32 p, U32 bytes) { (void)i; return list_get(arguments, p, bytes); }
U32 import_environ_sizes_get(wasmModuleInstance *i, U32 count, U32 bytes) { (void)i; return list_sizes(environment, count, bytes); }
U32 import_environ_get(wasmModuleInstance *i, U32 p, U32 bytes) { (void)i; return list_get(environment, p, bytes); }

U32 import_random_get(wasmModuleInstance *i, U32 p, U32 bytes) {
	(void)i;
	for (U32 done = 0; done < bytes;) {
		U32 n = bytes - done < 256 ? bytes - done : 256;
		if (getentropy((char *)at(p) + done, n)) return failed();
		done += n;
	}
	return E_OK;
}

U32 import_clock_time_get(wasmModuleInstance *i, U32 clock, U64 precision, U32 p) {
	(void)i, (void)precision;
	struct timespec t;
	if (clock_gettime(clock == 0 ? CLOCK_REALTIME : CLOCK_MONOTONIC, &t)) return failed();
	wr64(p, (uint64_t)t.tv_sec * 1000000000 + (uint64_t)t.tv_nsec);
	return E_OK;
}

// std sleeps with it; nothing polls files.
U32 import_poll_oneoff(wasmModuleInstance *i, U32 subscriptions, U32 events, U32 count, U32 ready_at) {
	(void)i;
	uint64_t shortest = UINT64_MAX;
	U32 first = 0;
	for (U32 n = 0; n < count; n++) {
		U32 s = subscriptions + 48 * n;
		if (*(uint8_t *)at(s + 8) != 0) return E_NOTSUP;
		uint64_t ns = rd64(s + 24);
		if (rd32(s + 40) & 1) {
			struct timespec t;
			clock_gettime(rd32(s + 16) == 0 ? CLOCK_REALTIME : CLOCK_MONOTONIC, &t);
			uint64_t now = (uint64_t)t.tv_sec * 1000000000 + (uint64_t)t.tv_nsec;
			ns = ns > now ? ns - now : 0;
		}
		if (ns < shortest) shortest = ns, first = s;
	}
	if (!count) return E_INVAL;
	struct timespec t = {(time_t)(shortest / 1000000000), (long)(shortest % 1000000000)};
	while (nanosleep(&t, &t) && errno == EINTR) {}
	memset(at(events), 0, 32);
	wr64(events, rd64(first));
	wr32(ready_at, 1);
	return E_OK;
}

void import_proc_exit(wasmModuleInstance *i, U32 code) {
	(void)i;
	platform_exit((int)code);
}

static void free_listing(File *f) {
	for (uint32_t n = 0; n < f->count; n++) free(f->names[n]);
	free(f->names);
	free(f->types);
	f->names = NULL, f->types = NULL, f->count = 0;
}

U32 import_fd_close(wasmModuleInstance *i, U32 fd) {
	(void)i;
	pthread_mutex_lock(&lock);
	File *f = file_at(fd);
	File was = f ? *f : (File){0};
	if (f) *f = (File){0};
	pthread_mutex_unlock(&lock);
	if (!was.used) return E_BADF;
	free_listing(&was);
	free(was.path);
	return was.directory || close(was.fd) == 0 ? E_OK : failed();
}

U32 import_fd_fdstat_get(wasmModuleInstance *i, U32 fd, U32 p) {
	(void)i;
	File *f = file_at(fd);
	if (!f) return E_BADF;
	memset(at(p), 0, 24);
	*(uint8_t *)at(p) = f->directory ? TYPE_DIRECTORY : fd < 3 ? TYPE_CHARACTERS : TYPE_FILE;
	wr16(p + 2, f->flags);
	wr64(p + 8, UINT64_MAX);
	wr64(p + 16, UINT64_MAX);
	return E_OK;
}

U32 import_fd_filestat_get(wasmModuleInstance *i, U32 fd, U32 p) {
	(void)i;
	File *f = file_at(fd);
	if (!f) return E_BADF;
	struct stat s;
	if (f->directory) {
		char full[MAX_PATH];
		snprintf(full, sizeof full, "%s/%s", root, f->path);
		if (stat(full, &s)) return failed();
	} else if (fstat(f->fd, &s)) {
		return failed();
	}
	put_stat(p, &s);
	return E_OK;
}

U32 import_fd_filestat_set_size(wasmModuleInstance *i, U32 fd, U64 size) {
	(void)i;
	File *f = file_at(fd);
	if (!f || f->directory) return E_BADF;
	return ftruncate(f->fd, (off_t)size) ? failed() : E_OK;
}

U32 import_fd_prestat_get(wasmModuleInstance *i, U32 fd, U32 p) {
	(void)i;
	if (fd != ROOT) return E_BADF;
	wr32(p, 0);
	wr32(p + 4, 1);
	return E_OK;
}
U32 import_fd_prestat_dir_name(wasmModuleInstance *i, U32 fd, U32 p, U32 bytes) {
	(void)i;
	if (fd != ROOT || bytes < 1) return E_BADF;
	*(char *)at(p) = '/';
	return E_OK;
}

static U32 transfer(U32 fd, U32 vectors, U32 count, U32 done_at, bool writing) {
	File *f = file_at(fd);
	if (!f || f->directory) return E_BADF;
	U32 done = 0;
	for (U32 n = 0; n < count; n++) {
		char *p = at(rd32(vectors + 8 * n));
		U32 left = rd32(vectors + 8 * n + 4);
		if (writing && (fd == 1 || fd == 2)) {
			host_log_text(p, left);
			done += left;
			continue;
		}
		char *const held = p;
		const U32 held_bytes = left;
		platform_kernel_uses(held, held_bytes);
		while (left) {
			ssize_t got = writing ? write(f->fd, p, left) : read(f->fd, p, left);
			if (got < 0 && errno == EINTR) continue;
			if (got < 0) {
				platform_kernel_done(held, held_bytes);
				if (done) goto out;
				return failed();
			}
			if (got == 0) {
				platform_kernel_done(held, held_bytes);
				goto out;
			}
			done += (U32)got, p += got, left -= (U32)got;
		}
		platform_kernel_done(held, held_bytes);
	}
out:
	wr32(done_at, done);
	return E_OK;
}
U32 import_fd_read(wasmModuleInstance *i, U32 fd, U32 v, U32 n, U32 done) { (void)i; return transfer(fd, v, n, done, false); }
U32 import_fd_write(wasmModuleInstance *i, U32 fd, U32 v, U32 n, U32 done) { (void)i; return transfer(fd, v, n, done, true); }

U32 import_fd_seek(wasmModuleInstance *i, U32 fd, U64 offset, U32 whence, U32 p) {
	(void)i;
	File *f = file_at(fd);
	if (!f || f->directory) return E_BADF;
	off_t r = lseek(f->fd, (off_t)offset, whence == 0 ? SEEK_SET : whence == 1 ? SEEK_CUR : SEEK_END);
	if (r < 0) return failed();
	wr64(p, (uint64_t)r);
	return E_OK;
}

static U32 read_listing(File *f) {
	char full[MAX_PATH];
	snprintf(full, sizeof full, "%s/%s", root, f->path);
	DIR *d = opendir(full);
	if (!d) return failed();
	free_listing(f);
	uint32_t room = 0;
	for (struct dirent *e; (e = readdir(d));) {
		if (f->count == room) {
			room = room ? room * 2 : 32;
			f->names = realloc(f->names, room * sizeof *f->names);
			f->types = realloc(f->types, room);
		}
		// What std gives as an entry's type, so one that isn't plainly a file or folder is looked at.
		uint8_t type = e->d_type == DT_DIR ? TYPE_DIRECTORY : e->d_type == DT_REG ? TYPE_FILE : 0;
		if (!type) {
			char path[MAX_PATH + 256];
			struct stat s;
			snprintf(path, sizeof path, "%s/%s", full, e->d_name);
			type = stat(path, &s) == 0 && S_ISDIR(s.st_mode) ? TYPE_DIRECTORY : TYPE_FILE;
		}
		f->types[f->count] = type;
		f->names[f->count++] = strdup(e->d_name);
	}
	closedir(d);
	return E_OK;
}

U32 import_fd_readdir(wasmModuleInstance *i, U32 fd, U32 p, U32 bytes, U64 cookie, U32 used_at) {
	(void)i;
	File *f = file_at(fd);
	if (!f || !f->directory) return E_BADF;
	if (cookie == 0) {
		U32 error = read_listing(f);
		if (error) return error;
	}
	U32 used = 0;
	for (uint64_t n = cookie; n < f->count && used < bytes; n++) {
		char entry[24 + 256] = {0};
		U32 length = strlen(f->names[n]);
		uint64_t next = LE64(n + 1), inode = LE64(n + 1);
		uint32_t stored = LE32(length);
		memcpy(entry, &next, 8);
		memcpy(entry + 8, &inode, 8);
		memcpy(entry + 16, &stored, 4);
		entry[20] = (char)f->types[n];
		memcpy(entry + 24, f->names[n], length);
		U32 size = 24 + length < bytes - used ? 24 + length : bytes - used;
		memcpy((char *)at(p) + used, entry, size);
		used += size;
	}
	wr32(used_at, used);
	return E_OK;
}

U32 import_path_open(wasmModuleInstance *i, U32 dir, U32 lookup, U32 p, U32 bytes, U32 how, U64 rights, U64 inherited, U32 flags,
		U32 fd_at) {
	(void)i, (void)lookup, (void)inherited;
	char below[MAX_PATH], full[MAX_PATH];
	U32 error = path_at(dir, p, bytes, below, full);
	if (error) return error;
	struct stat s;
	bool there = stat(full, &s) == 0;
	File f = {.used = true, .fd = -1, .flags = (uint16_t)flags};
	if (there && S_ISDIR(s.st_mode)) {
		if (how & 4) return E_EXIST;
		f.directory = true;
		f.path = strdup(below);
	} else {
		if (how & 2) return there ? E_NOTDIR : E_NOENT;
		bool writes = rights & 1 << 6, reads = rights & 1 << 1;
		int mode = writes ? reads ? O_RDWR : O_WRONLY : O_RDONLY;
		if (how & 1) mode |= O_CREAT;
		if (how & 4) mode |= O_EXCL;
		if (how & 8) mode |= O_TRUNC;
		if (flags & 1) mode |= O_APPEND;
		f.fd = open(full, mode, 0644);
		if (f.fd < 0) return failed();
	}
	pthread_mutex_lock(&lock);
	U32 fd = ROOT + 1;
	while (fd < MAX_FILES && files[fd].used) fd++;
	if (fd < MAX_FILES) files[fd] = f;
	pthread_mutex_unlock(&lock);
	if (fd == MAX_FILES) {
		if (f.fd >= 0) close(f.fd);
		free(f.path);
		return E_MFILE;
	}
	wr32(fd_at, fd);
	return E_OK;
}

#define ONE_PATH char below[MAX_PATH], full[MAX_PATH]; (void)i; U32 error = path_at(dir, p, bytes, below, full); if (error) return error
U32 import_path_create_directory(wasmModuleInstance *i, U32 dir, U32 p, U32 bytes) {
	ONE_PATH;
	return mkdir(full, 0755) ? failed() : E_OK;
}
U32 import_path_remove_directory(wasmModuleInstance *i, U32 dir, U32 p, U32 bytes) {
	ONE_PATH;
	return rmdir(full) ? failed() : E_OK;
}
U32 import_path_unlink_file(wasmModuleInstance *i, U32 dir, U32 p, U32 bytes) {
	ONE_PATH;
	return unlink(full) ? failed() : E_OK;
}
U32 import_path_filestat_get(wasmModuleInstance *i, U32 dir, U32 lookup, U32 p, U32 bytes, U32 out) {
	(void)lookup;
	ONE_PATH;
	struct stat s;
	if (stat(full, &s)) return failed();
	put_stat(out, &s);
	return E_OK;
}
// Links are followed, so none shows.
U32 import_path_readlink(wasmModuleInstance *i, U32 dir, U32 p, U32 bytes, U32 out, U32 room, U32 used_at) {
	(void)out, (void)room, (void)used_at;
	ONE_PATH;
	return E_INVAL;
}
U32 import_path_rename(wasmModuleInstance *i, U32 dir, U32 p, U32 bytes, U32 to_dir, U32 to, U32 to_bytes) {
	ONE_PATH;
	char to_below[MAX_PATH], to_full[MAX_PATH];
	error = path_at(to_dir, to, to_bytes, to_below, to_full);
	if (error) return error;
	return rename(full, to_full) ? failed() : E_OK;
}
// Only a faster copy to the game, which copies where there are none, as on the console's FAT drives.
U32 import_path_link(wasmModuleInstance *i, U32 dir, U32 lookup, U32 p, U32 bytes, U32 to_dir, U32 to, U32 to_bytes) {
	(void)i, (void)dir, (void)lookup, (void)p, (void)bytes, (void)to_dir, (void)to, (void)to_bytes;
	return E_NOTSUP;
}

bool wasi_host_path(uint32_t p, uint32_t bytes, char *out, size_t room) {
	char below[MAX_PATH], full[MAX_PATH];
	if (path_at(ROOT, p, bytes, below, full) != E_OK || strlen(full) >= room) return false;
	strcpy(out, full);
	return true;
}
