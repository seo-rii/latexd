-- Bindings installed once per job.
local byte = _byte
_byte = nil
function string.char(...)
    local s = ""
    for i=1,select("#",...) do
        local ch = byte(select(i,...))
        assert(ch, "expected a byte")
        s = s .. ch
    end
    return s
end
local emit = _emit
_emit = nil
math.random, math.randomseed = nil, nil
local function output(kind, ...)
    for i = 1,select("#",...) do
        local v = select(i,...)
        if type(v) == "table" then
            for j = 1,#v do output(kind, v[j]) end
        else
            assert(type(v) == "string" or type(v) == "number", "expected text")
            emit(kind,tostring(v))
        end
    end
end
tex = {}
setmetatable(tex,{__index=function(_,key)
    if key == "jobname" then return _jobname end
end})
function tex.sprint(...)
    output(0,...)
end
function tex.print(...)
    for i = 1,select("#",...) do
        if i > 1 then emit(0," ") end
        local v = select(i,...)
        output(0,v)
    end
end
local function log(kind,first,...)
    if first == "term and log" or first == "log" or first == "term" then
        output(kind,...)
    else
        output(kind,first,...)
    end
end
texio = {
    write = function(...) log(1,...) end,
    write_nl = function(...) log(2,...) end
}
status = {luatex_version=117, luatex_revision="0"}
