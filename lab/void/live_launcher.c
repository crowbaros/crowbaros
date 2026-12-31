/* Lets Base's launcher start without root where every account it names is the one that runs it. */
#include <grp.h>
#include <sys/types.h>
#include <unistd.h>

int chown(const char *path, uid_t owner, gid_t group)
{
    (void)path, (void)owner, (void)group;
    return 0;
}

int setgroups(size_t count, const gid_t *groups)
{
    (void)count, (void)groups;
    return 0;
}

int initgroups(const char *user, gid_t group)
{
    (void)user, (void)group;
    return 0;
}
