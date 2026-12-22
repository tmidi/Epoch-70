# Sourced by the scripts that need a port to be free. Must work on Linux and
# macOS (bash 3.2).

# True when something answers on 127.0.0.1:<port>. Connecting from bash finds
# listeners of every user, on Linux and macOS alike.
port_in_use() {
    (exec 3<>"/dev/tcp/127.0.0.1/$1") 2>/dev/null
}
