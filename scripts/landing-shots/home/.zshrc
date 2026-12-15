PROMPT='%F{green}❯%f '
RPROMPT=''
export PATH="$HOME/bin:$PATH"
case "$PWD" in
  */tidepool/src/parser) exec zsh "$HOME/demo/agent-codex.sh" ;;
  */tidepool/src) exec zsh "$HOME/demo/agent-claude.sh" ;;
  */tidepool/web) exec zsh "$HOME/demo/dev.sh" ;;
  */tidepool/docs) exec zsh "$HOME/demo/agent-done.sh" ;;
  */tidepool) [ -z "$DEMO_RAN" ] && export DEMO_RAN=1 && zsh "$HOME/demo/tests.sh" ;;
esac
