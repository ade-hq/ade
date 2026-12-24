#!/usr/bin/env bash
# Probe only, never merged (ADE-686): invented text in every kind of cell. The closing bar of each
# marked line belongs in cell 40.
e=$'\e'
printf '%s|\n' 'plain ASCII letters, forty cells wide...'
printf '%s|\n' 'кириллица в сорок ячеек, ровно до черты.'
printf '%s|\n' '漢字漢字漢字漢字漢字漢字漢字漢字漢字漢字'
printf '%s|\n' "${e}[1mbold forty cells wide, to the bar at 40.${e}[0m"
printf '%s|\n' "${e}[3mitalic forty cells wide, to the bar 40..${e}[0m"
printf '%s|\n' '┌──────────────────┬───────────────────┐'
printf '%s|\n' '└──────────────────┴───────────────────┘'
for n in 0 1 2 3 4 5 6 7; do printf '%s' "${e}[3${n}mfg-$n${e}[0m "; done; echo
for n in 0 1 2 3 4 5 6 7; do printf '%s' "${e}[9${n}mhi-$n${e}[0m "; done; echo
for n in 0 1 2 3 4 5 6 7; do printf '%s' "${e}[4${n}m bg-$n ${e}[0m"; done; echo
for n in 33 82 141 208 240 250; do printf '%s' "${e}[38;5;${n}mp-$n${e}[0m "; done; echo
printf '%s\n' "${e}[38;2;255;136;0mtrue-orange${e}[0m ${e}[48;2;0;95;135m true-blue ${e}[0m"
printf '%s\n' "${e}[2mdim${e}[0m ${e}[4munder${e}[0m ${e}[7minverse${e}[0m ${e}[9mstruck${e}[0m"
printf 'ADE686-%s\n' end
