// Linux only. Start from a small address space: wait4 includes the child's
// resident pages before exec, which otherwise sets a Python-sized floor.
#include <stdio.h>
#include <sys/resource.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

int main(int argc, char **argv) {
    if (argc < 2) return 2;
    struct timespec start, end;
    struct rusage usage;
    int status;
    if (clock_gettime(CLOCK_MONOTONIC, &start)) return 1;
    pid_t child = fork();
    if (child < 0) return 1;
    if (!child) {
        execv(argv[1], argv + 1);
        perror("execv");
        _exit(127);
    }
    if (wait4(child, &status, 0, &usage) != child || !WIFEXITED(status)) return 1;
    if (WEXITSTATUS(status)) return WEXITSTATUS(status);
    if (clock_gettime(CLOCK_MONOTONIC, &end)) return 1;
    double ms = (end.tv_sec - start.tv_sec) * 1000.0 + (end.tv_nsec - start.tv_nsec) / 1e6;
    printf("%.6f %ld\n", ms, usage.ru_maxrss);
    return 0;
}
