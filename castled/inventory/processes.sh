#!/usr/bin/env bash
# processes.sh -- every process running right now, busiest first. Read-only.
# MEMORY is in bytes; RUNNING FOR is in seconds.
set -u
printf 'PID\tACCOUNT\tCPU %%\tMEMORY\tRUNNING FOR\tPROGRAM\tCOMMAND\n'
ps -eo pid=,user:32=,pcpu=,rss=,etimes=,comm=,args= --sort=-pcpu 2>/dev/null |
    awk -v OFS='\t' '{
        cmd = ""; for (i = 7; i <= NF; i++) cmd = cmd (i > 7 ? " " : "") $i
        print $1, $2, $3, $4 * 1024, $5, $6, cmd
    }'
exit 0
