
if [[ $- == *i* ]] && command -v starship >/dev/null; then
  eval "$(starship init bash)"
fi
