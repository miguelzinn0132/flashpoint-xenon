// HTTP and HTTPS for the game, over libcurl and Mbed TLS on both platforms. Each call blocks its thread; the game makes
// them on threads of its own. Each thread keeps its connections, so a page of pictures shakes hands once a thread.
#include <curl/curl.h>
#include <mbedtls/ssl.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include <sys/socket.h>
#include <time.h>

#include "host.h"

#define AGENT "flashpoint-xenon/0.1"
enum { MAX_BODIES = 32, MAX_BODY = 24 << 20, MAX_URL = 64 << 10 };
// What a socket may hold before the game reads it: the console's own 16 KB held a download to some 1 MB a second from
// the internet; 255 KB, the most it takes, gave 5 to 8 (xsdk's docs/GUIDE.md, "Downloading").
enum { RECEIVE_BUFFER = 255 << 10 };
// A file being downloaded gathers this much before it's written: what came as it arrived went onto the drive in
// pieces of some 16 KB, at about 1 MB a second.
enum { FILE_BUFFER = 1 << 20 };

// What http_get returns below 0, as player/src/host.rs has them.
enum { FAILED = -1, FAILED_CERTIFICATE = -2, FAILED_OFFLINE = -3, FAILED_CANCELLED = -4, FAILED_FILE = -5 };

typedef struct {
	bool used;
	uint8_t *data;
	size_t size, room;
	FILE *file;
	bool file_failed;
	uint32_t progress; // three words of the game's: bytes so far, bytes in all, and 1 to stop
	char *file_buffer;
	CURL *curl;
} Body;
static Body bodies[MAX_BODIES];
static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static char certificates_path[512];
// The certificates built in, used when the file is missing: a default.xex copied on its own still connects.
extern const char BUILT_IN_CERTIFICATES[], BUILT_IN_CERTIFICATES_END[];
static bool built_in_certificates;

void net_init(const char *certificates) {
	snprintf(certificates_path, sizeof certificates_path, "%s", certificates);
	FILE *f = fopen(certificates_path, "rb");
	if (f) fclose(f);
	else built_in_certificates = true, host_log("net: no %s, so the built-in certificates are used", certificates_path);
	if (curl_global_init(CURL_GLOBAL_DEFAULT)) host_log("curl didn't start");
}

// A console whose clock was never set has every certificate from the future. Cloudflare answers plain HTTP with the
// date, so that is asked for once, and only when the clock reads earlier than this build: certificates are still checked,
// against that date.
static size_t take_date(char *p, size_t one, size_t n, void *to) {
	char line[64];
	if (one * n > 6 && one * n < sizeof line && !strncasecmp(p, "date:", 5)) {
		memcpy(line, p + 5, one * n - 5);
		line[one * n - 5] = 0;
		*(time_t *)to = curl_getdate(line, NULL);
	}
	return one * n;
}
static size_t drop(char *p, size_t one, size_t n, void *to) { (void)p, (void)to; return one * n; }
static bool fix_clock(const char *url) {
	static bool tried;
	if (time(NULL) >= (time_t)BUILD_TIME) return false;
	pthread_mutex_lock(&lock);
	bool first = !tried;
	tried = true;
	pthread_mutex_unlock(&lock);
	const char *host = strstr(url, "://");
	CURL *c = first && host ? curl_easy_init() : NULL;
	if (!c) return false;
	char plain[256];
	host += 3;
	snprintf(plain, sizeof plain, "http://%.*s/", (int)strcspn(host, "/:?"), host);
	time_t date = -1;
	curl_easy_setopt(c, CURLOPT_URL, plain);
	curl_easy_setopt(c, CURLOPT_NOBODY, 1L);
	curl_easy_setopt(c, CURLOPT_NOSIGNAL, 1L);
	curl_easy_setopt(c, CURLOPT_TIMEOUT, 20L);
	curl_easy_setopt(c, CURLOPT_USERAGENT, AGENT);
	curl_easy_setopt(c, CURLOPT_WRITEFUNCTION, drop);
	curl_easy_setopt(c, CURLOPT_HEADERFUNCTION, take_date);
	curl_easy_setopt(c, CURLOPT_HEADERDATA, &date);
	curl_easy_perform(c);
	curl_easy_cleanup(c);
	if (date < (time_t)BUILD_TIME) return false;
	host_log("the clock was behind this build; using the server's date");
	platform_set_time(date);
	return true;
}

static void say_cipher(CURL *curl);
static size_t take(char *p, size_t one, size_t n, void *to) {
	Body *b = to;
	size_t bytes = one * n;
	if (b->file) {
		if (b->curl) say_cipher(b->curl), b->curl = NULL;
		if (fwrite(p, 1, bytes, b->file) == bytes) return bytes;
		b->file_failed = true;
		return 0;
	}
	if (b->size + bytes > MAX_BODY) return 0;
	if (b->size + bytes > b->room) {
		size_t room = b->room ? b->room * 2 : 32768;
		while (room < b->size + bytes) room *= 2;
		uint8_t *grown = realloc(b->data, room);
		if (!grown) return 0;
		b->data = grown, b->room = room;
	}
	memcpy(b->data + b->size, p, bytes);
	b->size += bytes;
	return bytes;
}
// What every request has: the address, HTTPS's certificates and how long to wait. Keeps the connections.
static void start_request(CURL *curl, const char *url) {
	curl_easy_reset(curl);
	curl_easy_setopt(curl, CURLOPT_URL, url);
	curl_easy_setopt(curl, CURLOPT_PROTOCOLS_STR, "http,https");
	curl_easy_setopt(curl, CURLOPT_REDIR_PROTOCOLS_STR, "http,https");
	if (built_in_certificates) {
		struct curl_blob blob = {(void *)BUILT_IN_CERTIFICATES, (size_t)(BUILT_IN_CERTIFICATES_END - BUILT_IN_CERTIFICATES), CURL_BLOB_NOCOPY};
		curl_easy_setopt(curl, CURLOPT_CAINFO_BLOB, &blob);
	} else {
		curl_easy_setopt(curl, CURLOPT_CAINFO, certificates_path);
	}
	curl_easy_setopt(curl, CURLOPT_USERAGENT, AGENT);
	curl_easy_setopt(curl, CURLOPT_FOLLOWLOCATION, 1L);
	curl_easy_setopt(curl, CURLOPT_MAXREDIRS, 5L);
	curl_easy_setopt(curl, CURLOPT_NOSIGNAL, 1L);
	curl_easy_setopt(curl, CURLOPT_CONNECTTIMEOUT, 20L);
}
static int bigger_buffer(void *to, curl_socket_t socket, curlsocktype purpose) {
	(void)to;
	int bytes = RECEIVE_BUFFER;
	if (purpose == CURLSOCKTYPE_IPCXN) setsockopt(socket, SOL_SOCKET, SO_RCVBUF, (const void *)&bytes, sizeof bytes);
	return CURL_SOCKOPT_OK;
}
// The cipher the first HTTPS download got, in the log: what its speed depends on, the console's CPU deciphering
// ChaCha20-Poly1305 at 5 to 8 MB a second and AES-256-GCM at about 1.9. Mbed TLS offers ChaCha20 first.
static void say_cipher(CURL *curl) {
	static bool said;
	struct curl_tlssessioninfo *info = NULL;
	if (said || curl_easy_getinfo(curl, CURLINFO_TLS_SSL_PTR, &info) || !info || info->backend != CURLSSLBACKEND_MBEDTLS || !info->internals) return;
	said = true;
	host_log("net: %s, %s", mbedtls_ssl_get_version(info->internals), mbedtls_ssl_get_ciphersuite(info->internals));
}
static int progress(void *to, curl_off_t total, curl_off_t now, curl_off_t a, curl_off_t c) {
	(void)a, (void)c;
	Body *b = to;
	if (!b->progress) return 0;
	wr32(b->progress, (uint32_t)now);
	wr32(b->progress + 4, (uint32_t)total);
	return rd32(b->progress + 8) != 0;
}

// Gets a URL, into the file named if there's a name and into memory if not. Returns the HTTP status, or an error below 0;
// the body's handle goes to `handle_at`, 0 for none.
// A URL may be long, as a search for a list of games by their ids is, so it's copied out to the heap.
static U32 http_get(const char *url, U32 path_at, U32 path_bytes, U32 progress_at, U32 handle_at);
U32 import_http_get(wasmModuleInstance *i, U32 url_at, U32 url_bytes, U32 path_at, U32 path_bytes, U32 progress_at, U32 handle_at) {
	(void)i;
	wr32(handle_at, 0);
	char *url = url_bytes < MAX_URL ? malloc(url_bytes + 1) : NULL;
	if (!url) return (U32)FAILED;
	memcpy(url, at(url_at), url_bytes);
	url[url_bytes] = 0;
	U32 r = http_get(url, path_at, path_bytes, progress_at, handle_at);
	free(url);
	return r;
}
static U32 http_get(const char *url, U32 path_at, U32 path_bytes, U32 progress_at, U32 handle_at) {
	static __thread CURL *curl;
	char path[512];
	if (!curl && !(curl = curl_easy_init())) return (U32)FAILED;

	pthread_mutex_lock(&lock);
	Body *b = NULL;
	for (int n = 0; n < MAX_BODIES && !b; n++)
		if (!bodies[n].used) b = &bodies[n];
	if (b) *b = (Body){.used = true, .progress = progress_at};
	pthread_mutex_unlock(&lock);
	if (!b) return (U32)FAILED;
	if (path_bytes && (!wasi_host_path(path_at, path_bytes, path, sizeof path) || !(b->file = fopen(path, "wb")))) {
		b->used = false;
		return (U32)FAILED_FILE;
	}
	if (b->file && (b->file_buffer = malloc(FILE_BUFFER))) setvbuf(b->file, b->file_buffer, _IOFBF, FILE_BUFFER);
	if (b->file && strncmp(url, "https:", 6) == 0) b->curl = curl;

	char why[CURL_ERROR_SIZE] = "";
	start_request(curl, url);
	curl_easy_setopt(curl, CURLOPT_LOW_SPEED_LIMIT, 100L);
	curl_easy_setopt(curl, CURLOPT_LOW_SPEED_TIME, 30L);
	curl_easy_setopt(curl, CURLOPT_BUFFERSIZE, 65536L);
	curl_easy_setopt(curl, CURLOPT_SOCKOPTFUNCTION, bigger_buffer);
	curl_easy_setopt(curl, CURLOPT_ERRORBUFFER, why);
	curl_easy_setopt(curl, CURLOPT_WRITEFUNCTION, take);
	curl_easy_setopt(curl, CURLOPT_WRITEDATA, b);
	curl_easy_setopt(curl, CURLOPT_NOPROGRESS, 0L);
	curl_easy_setopt(curl, CURLOPT_XFERINFOFUNCTION, progress);
	curl_easy_setopt(curl, CURLOPT_XFERINFODATA, b);
	struct timespec began, ended;
	clock_gettime(CLOCK_MONOTONIC, &began);
	CURLcode r = curl_easy_perform(curl);
	if (r == CURLE_PEER_FAILED_VERIFICATION && fix_clock(url)) r = curl_easy_perform(curl);
	long status = 0;
	curl_easy_getinfo(curl, CURLINFO_RESPONSE_CODE, &status);
	if (b->file && fclose(b->file)) b->file_failed = true;
	free(b->file_buffer);
	b->file_buffer = NULL;
	bool to_file = b->file != NULL;
	b->file = NULL;
	if (r || b->file_failed) {
		if (r != CURLE_ABORTED_BY_CALLBACK) host_log("http: %s: %s", url, why[0] ? why : curl_easy_strerror(r));
		bool file_failed = b->file_failed;
		free(b->data);
		b->used = false;
		if (file_failed) return (U32)FAILED_FILE;
		switch (r) {
		case CURLE_PEER_FAILED_VERIFICATION: case CURLE_SSL_CACERT_BADFILE: return (U32)FAILED_CERTIFICATE;
		case CURLE_COULDNT_RESOLVE_HOST: case CURLE_COULDNT_CONNECT: return (U32)FAILED_OFFLINE;
		case CURLE_ABORTED_BY_CALLBACK: return (U32)FAILED_CANCELLED;
		default: return (U32)FAILED;
		}
	}
	curl_off_t got = 0;
	clock_gettime(CLOCK_MONOTONIC, &ended);
	curl_easy_getinfo(curl, CURLINFO_SIZE_DOWNLOAD_T, &got);
	const double seconds = (double)(ended.tv_sec - began.tv_sec) + (ended.tv_nsec - began.tv_nsec) / 1e9;
	if (to_file && got > 1 << 20 && seconds > 0)
		host_log("net: %.1f MB in %.1f s, %.1f MB a second", got / 1e6, seconds, got / 1e6 / seconds);
	if (to_file) b->used = false;
	else wr32(handle_at, (uint32_t)(b - bodies) + 1);
	return (U32)status;
}
// Sends `body` as plain text to a URL, as a crash report goes. Returns the HTTP status, or an error below 0 as
// http_get's; what the server answers is left out.
U32 import_http_post(wasmModuleInstance *i, U32 url_at, U32 url_bytes, U32 body_at, U32 body_bytes) {
	(void)i;
	static __thread CURL *curl;
	if (!curl && !(curl = curl_easy_init())) return (U32)FAILED;
	char *url = url_bytes < MAX_URL ? malloc(url_bytes + 1) : NULL;
	if (!url) return (U32)FAILED;
	memcpy(url, at(url_at), url_bytes);
	url[url_bytes] = 0;
	struct curl_slist *headers = curl_slist_append(NULL, "Content-Type: text/plain; charset=utf-8");
	start_request(curl, url);
	curl_easy_setopt(curl, CURLOPT_TIMEOUT, 60L);
	curl_easy_setopt(curl, CURLOPT_POST, 1L);
	curl_easy_setopt(curl, CURLOPT_HTTPHEADER, headers);
	platform_kernel_uses(at(body_at), body_bytes);
	curl_easy_setopt(curl, CURLOPT_POSTFIELDS, (const char *)at(body_at));
	curl_easy_setopt(curl, CURLOPT_POSTFIELDSIZE, (long)body_bytes);
	curl_easy_setopt(curl, CURLOPT_WRITEFUNCTION, drop);
	CURLcode r = curl_easy_perform(curl);
	if (r == CURLE_PEER_FAILED_VERIFICATION && fix_clock(url)) r = curl_easy_perform(curl);
	long status = 0;
	curl_easy_getinfo(curl, CURLINFO_RESPONSE_CODE, &status);
	platform_kernel_done(at(body_at), body_bytes);
	curl_slist_free_all(headers);
	if (r) host_log("http: %s: %s", url, curl_easy_strerror(r));
	free(url);
	switch (r) {
	case CURLE_OK: return (U32)status;
	case CURLE_PEER_FAILED_VERIFICATION: case CURLE_SSL_CACERT_BADFILE: return (U32)FAILED_CERTIFICATE;
	case CURLE_COULDNT_RESOLVE_HOST: case CURLE_COULDNT_CONNECT: return (U32)FAILED_OFFLINE;
	default: return (U32)FAILED;
	}
}
U32 import_http_size(wasmModuleInstance *i, U32 handle) { (void)i; return (U32)bodies[handle - 1].size; }
// Copies a body out and lets it go.
void import_http_take(wasmModuleInstance *i, U32 handle, U32 to) {
	(void)i;
	Body *b = &bodies[handle - 1];
	if (to && b->size) memcpy(at(to), b->data, b->size);
	free(b->data);
	b->data = NULL;
	b->used = false;
}
