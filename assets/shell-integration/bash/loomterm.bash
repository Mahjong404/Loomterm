# Loomterm: load the usual startup files, report folder and title, mark prompts and commands.
[ "${_loomterm_loaded-}" = "$$" ] && builtin return 0
_loomterm_loaded=$$
builtin export -n _loomterm_loaded
if [ -n "${LOOMTERM_BASH_LOGIN-}" ]; then
  builtin unset LOOMTERM_BASH_LOGIN
  [ -r /etc/profile ] && builtin source /etc/profile
  for _loomterm_file in ~/.bash_profile ~/.bash_login ~/.profile; do
    if [ -r "$_loomterm_file" ]; then
      builtin source "$_loomterm_file"
      break
    fi
  done
  builtin unset _loomterm_file
else
  [ -r ~/.bashrc ] && builtin source ~/.bashrc
fi
_loomterm_ran=
_loomterm_n=0
_loomterm_ps0=
# MSYS's bash names a folder as Windows does: pwd -W.
_loomterm_msys=
builtin pwd -W >/dev/null 2>&1 && _loomterm_msys=1
if (( BASH_VERSINFO[0] * 100 + BASH_VERSINFO[1] >= 404 )); then
  # PS0 runs in the shell, so its subscript can note that a command ran.
  _loomterm_ps0='${_loomterm_note[_loomterm_ran=1]-}\e]133;C;aid=loomterm\a'
fi
_loomterm_prompt() {
  builtin local ret=$? LC_ALL=C char url= win= i title dir="$PWD"
  if [ -n "$_loomterm_ran" ]; then
    builtin printf '\e]133;D;%s;aid=loomterm\a' "$ret"
    _loomterm_ran=
  fi
  [ -n "$_loomterm_ps0" ] || _loomterm_d=([1]=$'\e]133;D;'"$ret"$';aid=loomterm\a')
  if [ -n "${LOOMTERM_WSL-}" ]; then
    # Under WSL the folder goes as Windows names it: a drive's, or the distribution's share.
    dir=$(wslpath -w "$PWD" 2>/dev/null) || dir=
    dir=${dir//\\//}
    case $dir in //*) ;; ?:*) dir=/$dir ;; *) dir= ;; esac
  elif [ -n "$_loomterm_msys" ]; then
    # C:/x or //host/share; x keeps a name's last newline.
    dir=$(builtin pwd -W; builtin printf x)
    dir=${dir%$'\nx'}
    # Windows holds controls and "*:<>?| at U+F000 up.
    win=${dir:0:2}
    for (( i = 2; i < ${#dir}; i++ )); do
      char=${dir:i:1}
      if [[ $char == [$'\x01'-$'\x1f'] || '"*:<>?|' == *"$char"* ]]; then
        builtin printf -v char '%d' "'$char"
        builtin printf -v char '\\xef\\x%02x\\x%02x' $(( 0x80 + (char >> 6) )) $(( 0x80 + (char & 63) ))
        builtin printf -v char '%b' "$char"
      fi
      win+=$char
    done
    dir=$win
    case $dir in //*) ;; ?:*) dir=/$dir ;; *) dir= ;; esac
  fi
  for (( i = 0; i < ${#dir}; i++ )); do
    char=${dir:i:1}
    case $char in
      [[:cntrl:]]|%) builtin printf -v char '%%%02X' "'$char" ;;
    esac
    url+=$char
  done
  title=${PWD##*/}
  [ -n "$dir" ] && builtin printf '\e]7;file://%s\a' "$url"
  builtin printf '\e]2;%s\a' "${title//[[:cntrl:]]/}"
  builtin return $ret
}
# Last, after anything that sets PS1 or PS0.
_loomterm_mark() {
  if [[ $PS1 != *'\e]133;A'* ]]; then
    if [ -z "$_loomterm_ps0" ] && builtin shopt -q promptvars; then
      # bash 3.2 has no PS0; \#, the command number, moves once a command ran.
      PS1='\[${_loomterm_d[_loomterm_n && \# != _loomterm_n]-}${_loomterm_note[_loomterm_n = \#]-}\e]133;A;aid=loomterm\a\]'"$PS1"'\[\e]133;B\a\]'
    else
      PS1='\[\e]133;A;aid=loomterm\a\]'"$PS1"'\[\e]133;B\a\]'
    fi
  fi
  if [ -n "$_loomterm_ps0" ] && builtin shopt -q promptvars && [[ ${PS0-} != *"$_loomterm_ps0"* ]]; then
    PS0=$_loomterm_ps0${PS0-}
  fi
}
if (( BASH_VERSINFO[0] * 100 + BASH_VERSINFO[1] >= 501 )) &&
   [[ $(builtin declare -p PROMPT_COMMAND 2>/dev/null) == 'declare -'*a*' PROMPT_COMMAND='* ]]; then
  PROMPT_COMMAND=(_loomterm_prompt "${PROMPT_COMMAND[@]}" _loomterm_mark)
else
  PROMPT_COMMAND="_loomterm_prompt${PROMPT_COMMAND:+;$PROMPT_COMMAND};_loomterm_mark"
fi
# PS0 and the prompt mark a command only through expansions, which promptvars turns on.
builtin shopt -q promptvars || builtin printf 'Loomterm: bash marks no command while promptvars is off (shopt -s promptvars)\n' >&2
