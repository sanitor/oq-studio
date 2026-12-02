#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

#include <libimobiledevice/afc.h>
#include <libimobiledevice/house_arrest.h>
#include <libimobiledevice/libimobiledevice.h>
#include <plist/plist.h>

static int upload(afc_client_t afc, const char *target, const char *source) {
    FILE *file = source ? fopen(source, "rb") : NULL;
    if (source && !file) return -1;
    uint64_t handle;
    int status = afc_file_open(afc, target, AFC_FOPEN_WRONLY, &handle);
    if (!status) {
        char data[32768];
        while (file) {
            size_t size = fread(data, 1, sizeof data, file);
            if (!size) break;
            uint32_t written;
            status = afc_file_write(afc, handle, data, (uint32_t)size, &written);
            if (status || written != size) {
                if (!status) status = -1;
                break;
            }
        }
        int close_status = afc_file_close(afc, handle);
        if (!status) status = close_status;
    }
    if (file) {
        if (!status && ferror(file)) status = -1;
        fclose(file);
    }
    return status;
}

static int download(afc_client_t afc, const char *source, const char *target, unsigned timeout_ms) {
    uint64_t handle;
    int status;
    const uint64_t started = clock_gettime_nsec_np(CLOCK_MONOTONIC_RAW);
    do {
        status = afc_file_open(afc, source, AFC_FOPEN_RDONLY, &handle);
        if (status != AFC_E_OBJECT_NOT_FOUND) break;
        usleep(25000);
    } while ((clock_gettime_nsec_np(CLOCK_MONOTONIC_RAW) - started) / 1000000 < timeout_ms);
    if (status) return status;

    char **metadata = NULL;
    status = afc_get_file_info(afc, source, &metadata);
    if (status) {
        afc_file_close(afc, handle);
        return status;
    }
    uint64_t remaining = 0;
    for (char **field = metadata; *field && field[1]; field += 2) {
        if (!strcmp(*field, "st_size")) remaining = strtoull(field[1], NULL, 10);
    }
    afc_dictionary_free(metadata);
    // Reading past the recorded size can surface as an AFC transport error.
    // The completed HTTP response always contains at least the status line.
    if (!remaining) {
        afc_file_close(afc, handle);
        return AFC_E_NOT_ENOUGH_DATA;
    }
    FILE *file = fopen(target, "wb");
    if (!file) {
        afc_file_close(afc, handle);
        return -1;
    }
    char data[65536];
    while (remaining) {
        uint32_t count;
        uint32_t limit = remaining < sizeof data ? (uint32_t)remaining : sizeof data;
        status = afc_file_read(afc, handle, data, limit, &count);
        if (status || !count || count > limit || fwrite(data, 1, count, file) != count) {
            if (!status) status = -1;
            break;
        }
        remaining -= count;
    }
    if (fclose(file) != 0 && !status) status = -1;
    int close_status = afc_file_close(afc, handle);
    if (!status) status = close_status;
    if (!status) afc_remove_path(afc, source);
    return status;
}

int main(int argc, char **argv) {
    const char prefix[] = "Documents/oq-ui-";
    if (argc != 4 || strcmp(argv[2], "org.openquartz.StudioHardwareAcceptance") ||
        strncmp(argv[3], prefix, sizeof prefix - 1)) return 2;
    const char *directory = argv[3];
    const char *run = directory + sizeof prefix - 1;
    if (strlen(run) != 32 || strspn(run, "0123456789abcdef") != 32) return 2;
    idevice_t device = NULL;
    house_arrest_client_t house = NULL;
    afc_client_t afc = NULL;
    plist_t result = NULL;
    int error;
    if ((error = idevice_new_with_options(&device, argv[1], IDEVICE_LOOKUP_USBMUX | IDEVICE_LOOKUP_NETWORK))) {
        fprintf(stderr, "AFC device lookup failed (%d)\n", error);
        return 1;
    }
    if ((error = house_arrest_client_start_service(device, &house, "OpenQuartz Studio E2E")) ||
        (error = house_arrest_send_command(house, "VendContainer", argv[2])) ||
        (error = house_arrest_get_result(house, &result))) {
        fprintf(stderr, "AFC sandbox service failed (%d)\n", error);
        return 1;
    }
    if (plist_dict_get_item(result, "Error")) {
        fputs("AFC denied access to the Studio test sandbox\n", stderr);
        return 1;
    }
    plist_free(result);
    if ((error = afc_client_new_from_house_arrest_client(house, &afc))) {
        fprintf(stderr, "AFC sandbox connection failed (%d)\n", error);
        return 1;
    }
    puts("ready");
    fflush(stdout);
    char *line = NULL;
    size_t length = 0;
    // One line per request from the host. Files and the marker are exchanged
    // inside the test application's sandbox using a single AFC connection.
    while (getline(&line, &length, stdin) > 0) {
        char *rest = line;
        char *name = strsep(&rest, "\t");
        char *source = strsep(&rest, "\t");
        char *target = strsep(&rest, "\t");
        if (!name || !source || !target || !rest || strlen(name) != 36 ||
            strspn(name, "0123456789abcdef-") != 36) {
            puts("invalid request");
            fflush(stdout);
            continue;
        }
        unsigned timeout = (unsigned)strtoul(rest, NULL, 10);
        char request[256], marker[256], response[256];
        snprintf(request, sizeof request, "%s/%s.http", directory, name);
        snprintf(marker, sizeof marker, "%s/%s.ready", directory, name);
        snprintf(response, sizeof response, "%s/%s.response", directory, name);
        error = upload(afc, request, source);
        if (!error) error = upload(afc, marker, NULL);
        if (!error) error = download(afc, response, target, timeout);
        printf("%s %d\n", name, error);
        fflush(stdout);
    }
    free(line);
    afc_client_free(afc);
    house_arrest_client_free(house);
    idevice_free(device);
    return 0;
}
