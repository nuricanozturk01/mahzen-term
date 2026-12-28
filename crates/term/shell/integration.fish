# MahzenTerm shell integration for fish. Turn off with `shell_integration = false` under [terminal].
# fish 4 marks its prompts by itself.
if status is-interactive; and string match -qr '^[0-3]\.' -- $version
    function _mahzenterm_prompt --on-event fish_prompt
        printf '\e]133;A\a'
    end
    function _mahzenterm_preexec --on-event fish_preexec
        if test (string length -- "$argv[1]") -lt 1200
            printf '\e]133;C;cmdline_url=%s\a' (string escape --style=url -- "$argv[1]")
        else
            printf '\e]133;C\a'
        end
    end
    function _mahzenterm_postexec --on-event fish_postexec
        printf '\e]133;D;%s\a' $status
    end
end
