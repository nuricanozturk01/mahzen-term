# MahzenTerm shell integration for bash. Turn off with `shell_integration = false` under [terminal].
# bash reads this file instead of its own startup files, so load those first.
if [ -n "${MAHZENTERM_LOGIN-}" ]; then
  unset MAHZENTERM_LOGIN
  [ -r /etc/profile ] && . /etc/profile
  for _mahzenterm_file in ~/.bash_profile ~/.bash_login ~/.profile; do
    if [ -r "$_mahzenterm_file" ]; then
      . "$_mahzenterm_file"
      break
    fi
  done
  unset _mahzenterm_file
elif [ -r ~/.bashrc ]; then
  . ~/.bashrc
fi

_mahzenterm_prompt() {
  local code=$?
  printf '\033]133;D;%s\007\033]133;A\007' "$code"
  return $code
}
# Runs last: prompt themes set PS1 in PROMPT_COMMAND.
_mahzenterm_input() {
  case "$PS1" in
    *'133;B'*) ;;
    *) PS1="$PS1"'\[\e]133;B\a\]' ;;
  esac
}
# PS0 needs bash 4.4; without it output is not told apart from the command line.
PS0='\e]133;C\a'"${PS0-}"
if [ "${#PROMPT_COMMAND[@]}" -gt 1 ]; then
  PROMPT_COMMAND=(_mahzenterm_prompt "${PROMPT_COMMAND[@]}" _mahzenterm_input)
else
  PROMPT_COMMAND="_mahzenterm_prompt
${PROMPT_COMMAND-}
_mahzenterm_input"
fi
