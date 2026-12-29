-- Bindings installed once per job.
local byte = _byte
_byte = false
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
_emit = false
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

-- Each invocation sees the registers and font at its point in the input.
local put = _put
_put = false
local function integer(value,lo,hi)
    assert(type(value) == "number" and value >= lo and value <= hi and
           value == math.floor(value), "integer out of range")
    return math.floor(value)
end

local function registers(base,limit)
    local function get(index)
        local key = base + integer(index,0,32767)
        return _regs[key] or 0
    end
    local function set(first,second,third)
        local global = first == "global"
        local index,value = first,second
        if global then index,value = second,third end
        local key = base + integer(index,0,32767)
        value = integer(value,-limit,limit)
        _regs[key] = value
        put(global and 2 or 1,key,value)
    end
    local proxy = setmetatable({}, {
        __index = function(_,key) return get(key) end,
        __newindex = function(_,key,value) set(key,value) end
    })
    return proxy,get,set
end
tex.count,tex.getcount,tex.setcount = registers(0,2147483647)
tex.dimen,tex.getdimen,tex.setdimen = registers(32768,1073741823)
font = {current=function() return _font end}
