/* Ring buffer with an optional trace. */
#include <stddef.h>

#define CAPACITY 16
#ifdef TRACE
extern void trace(const char *text);
#else
#define trace(text) ((void)0)
#endif

#if CAPACITY > 8
typedef unsigned int count_t;
#endif

enum state { EMPTY = 0, READY = 1 };

struct ring {
    int items[CAPACITY];
    count_t used;
    enum state state;
};

static int push(struct ring *ring, int item)
{
    if (ring->used >= CAPACITY || item < 0) {
        trace("full");
        return -1;
    }
    ring->items[ring->used++] = item;
    ring->state = READY;
    return 0;
}

int total(const struct ring *ring, int limit)
{
    int sum = 0;
    for (count_t i = 0; i < ring->used; i++) {
        if (ring->items[i] == limit)
            continue;
        if (ring->items[i] > 100 && limit != 3)
            break;
        sum += ring->items[i] * 2;
    }
    switch (sum % 3) {
    case 1:
        return push((struct ring *)0, 1) - sum;
    default:
        return sum;
    }
}
