// Measures how long Windows keeps a real-time thread waiting. Runs in the VM and on the host.
//
//   pause_probe timer [seconds] [limitMs]        wakes every 1 ms, like an audio thread
//   pause_probe spin  [seconds] [limitMs] [cpu]  never sleeps; a gap means the processor was taken away
//
// "spin" keeps one processor fully busy at the highest priority: use it in the VM only, with at
// least 2 processors, and briefly. Needs administrator rights for the real-time priority class.
// Exit code: 0 = measured, 2 = could not measure.
#include <windows.h>
#include <timeapi.h>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <vector>
#pragma comment(lib, "winmm.lib")

struct Gap { double ms; FILETIME at; DWORD cpu; };

int main(int argc, char** argv)
{
    const bool spin = argc > 1 && !strcmp(argv[1], "spin");
    if (argc < 2 || (!spin && strcmp(argv[1], "timer"))) { puts("pause_probe timer|spin [seconds] [limitMs] [cpu]"); return 2; }
    const int seconds = argc > 2 ? atoi(argv[2]) : 15;
    const double limit = argc > 3 ? atof(argv[3]) : 3.0;
    const int cpu = argc > 4 ? atoi(argv[4]) : 0;
    if (seconds < 1 || seconds > 3600 || (spin && seconds > 60) || limit <= 0 || cpu < 0 || cpu > 63) { puts("bad value"); return 2; }

    SYSTEM_INFO si;
    GetSystemInfo(&si);
    if (spin && si.dwNumberOfProcessors < 2) { puts("spin needs 2 processors"); return 2; }

    SetPriorityClass(GetCurrentProcess(), REALTIME_PRIORITY_CLASS);
    if (GetPriorityClass(GetCurrentProcess()) != REALTIME_PRIORITY_CLASS) { puts("no real-time priority: run as administrator"); return 2; }
    SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
    if (spin && !SetThreadAffinityMask(GetCurrentThread(), 1ull << cpu)) { puts("no such processor"); return 2; }

    HANDLE timer = nullptr;
    if (!spin) {
        timeBeginPeriod(1);
        timer = CreateWaitableTimerExW(nullptr, nullptr, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS);
        if (!timer) { printf("no high-resolution timer (%lu)\n", GetLastError()); return 2; }
    }

    std::vector<Gap> gaps;
    gaps.reserve(100000);
    const double edges[] = { 1.5, 2, 3, 5, 10, 20, 50 };
    unsigned long long hist[8] = {}, looks = 0;
    double longest = 0;
    LARGE_INTEGER f, start, last, now;
    QueryPerformanceFrequency(&f);
    QueryPerformanceCounter(&start);
    last = start;
    for (;;) {
        if (!spin) {
            LARGE_INTEGER due;
            due.QuadPart = -10000;
            if (!SetWaitableTimer(timer, &due, 0, nullptr, nullptr, FALSE) ||
                WaitForSingleObject(timer, 5000) != WAIT_OBJECT_0) { puts("the timer failed"); return 2; }
        }
        QueryPerformanceCounter(&now);
        const double ms = double(now.QuadPart - last.QuadPart) * 1000.0 / double(f.QuadPart);
        last = now;
        ++looks;
        int b = 0;
        while (b < 7 && ms >= edges[b]) ++b;
        ++hist[b];
        if (ms > longest) longest = ms;
        if (ms >= limit && gaps.size() < gaps.capacity()) {
            Gap g{ ms, {}, GetCurrentProcessorNumber() };
            GetSystemTimePreciseAsFileTime(&g.at);
            gaps.push_back(g);
        }
        if (now.QuadPart - start.QuadPart >= f.QuadPart * seconds) break;
    }
    SetPriorityClass(GetCurrentProcess(), NORMAL_PRIORITY_CLASS);
    SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_NORMAL);
    if (!spin) timeEndPeriod(1);

    printf("%s %d s, %lu processors, %llu looks, longest %.2f ms, %zu gaps of %.1f ms or more\n",
           argv[1], seconds, si.dwNumberOfProcessors, looks, longest, gaps.size(), limit);
    printf("  ms: <1.5 %llu | 1.5-2 %llu | 2-3 %llu | 3-5 %llu | 5-10 %llu | 10-20 %llu | 20-50 %llu | >=50 %llu\n",
           hist[0], hist[1], hist[2], hist[3], hist[4], hist[5], hist[6], hist[7]);
    for (size_t i = 0; i < gaps.size() && i < 40; ++i) {
        SYSTEMTIME t;
        FileTimeToSystemTime(&gaps[i].at, &t);
        printf("  %02u:%02u:%02u.%03u UTC  %.2f ms  cpu %lu\n", t.wHour, t.wMinute, t.wSecond, t.wMilliseconds, gaps[i].ms, gaps[i].cpu);
    }
    if (gaps.size() > 40) printf("  ... and %zu more\n", gaps.size() - 40);
    return 0;
}
