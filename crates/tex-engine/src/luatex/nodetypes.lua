-- Numeric identifiers reported by the LuaTeX 1.17 public node queries.
-- Enumerating a type does not make it safe to allocate or write it.
local enums={
    types={
        [0]="hlist",[1]="vlist",[2]="rule",[3]="ins",[4]="mark",[5]="adjust",[6]="boundary",
        [7]="disc",[8]="whatsit",[9]="local_par",[10]="dir",[11]="math",[12]="glue",[13]="kern",
        [14]="penalty",[15]="unset",[16]="style",[17]="choice",[18]="noad",[19]="radical",
        [20]="fraction",[21]="accent",[22]="fence",[23]="math_char",[24]="sub_box",
        [25]="sub_mlist",[26]="math_text_char",[27]="delim",[28]="margin_kern",[29]="glyph",
        [30]="align_record",[31]="pseudo_file",[32]="pseudo_line",[33]="page_insert",
        [34]="split_insert",[35]="expr_stack",[36]="nested_list",[37]="span",[38]="attribute",
        [39]="glue_spec",[40]="attribute_list",[41]="temp",[42]="align_stack",
        [43]="movement_stack",[44]="if_stack",[45]="unhyphenated",[46]="hyphenated",
        [47]="delta",[48]="passive",[49]="shape",
    },
    rule={
        [0]="normal",[1]="box",[2]="image",[3]="empty",[4]="user",[5]="over",[6]="under",
        [7]="fraction",[8]="radical",[9]="outline",
    },
    adjust={
        [0]="normal",[1]="pre",
    },
    boundary={
        [0]="cancel",[1]="user",[2]="protrusion",[3]="word",
    },
    disc={
        [0]="discretionary",[1]="explicit",[2]="automatic",[3]="regular",[4]="first",
        [5]="second",
    },
    dir={
        [0]="normal",[1]="cancel",
    },
    math={
        [0]="beginmath",[1]="endmath",
    },
    glue={
        [0]="userskip",[1]="lineskip",[2]="baselineskip",[3]="parskip",[4]="abovedisplayskip",
        [5]="belowdisplayskip",[6]="abovedisplayshortskip",[7]="belowdisplayshortskip",
        [8]="leftskip",[9]="rightskip",[10]="topskip",[11]="splittopskip",[12]="tabskip",
        [13]="spaceskip",[14]="xspaceskip",[15]="parfillskip",[16]="mathskip",[17]="thinmuskip",
        [18]="medmuskip",[19]="thickmuskip",[98]="conditionalmathskip",[99]="muglue",
        [100]="leaders",[101]="cleaders",[102]="xleaders",[103]="gleaders",
    },
    kern={
        [0]="fontkern",[1]="userkern",[2]="accentkern",[3]="italiccorrection",
    },
    penalty={
        [0]="userpenalty",[1]="linebreakpenalty",[2]="linepenalty",[3]="wordpenalty",
        [4]="finalpenalty",[5]="noadpenalty",[6]="beforedisplaypenalty",
        [7]="afterdisplaypenalty",[8]="equationnumberpenalty",
    },
    noad={
        [0]="ord",[1]="opdisplaylimits",[2]="oplimits",[3]="opnolimits",[4]="bin",[5]="rel",
        [6]="open",[7]="close",[8]="punct",[9]="inner",[10]="under",[11]="over",[12]="vcenter",
    },
    radical={
        [0]="radical",[1]="uradical",[2]="uroot",[3]="uunderdelimiter",[4]="uoverdelimiter",
        [5]="udelimiterunder",[6]="udelimiterover",
    },
    accent={
        [0]="bothflexible",[1]="fixedtop",[2]="fixedbottom",[3]="fixedboth",
    },
    fence={
        [0]="unset",[1]="left",[2]="middle",[3]="right",[4]="no",
    },
    glyph={
        [0]="unset",[1]="character",[2]="ligature",[4]="ghost",[8]="left",[16]="right",
    },
    hlist={
        [0]="unknown",[1]="line",[2]="box",[3]="indent",[4]="alignment",[5]="cell",
        [6]="equation",[7]="equationnumber",[8]="math",[9]="mathchar",[10]="hextensible",
        [11]="vextensible",[12]="hdelimiter",[13]="vdelimiter",[14]="overdelimiter",
        [15]="underdelimiter",[16]="numerator",[17]="denominator",[18]="limits",[19]="fraction",
        [20]="nucleus",[21]="sup",[22]="sub",[23]="degree",[24]="scripts",[25]="over",
        [26]="under",[27]="accent",[28]="radical",
    },
    whatsits={
        [0]="open",[1]="write",[2]="close",[3]="special",[4]="late_special",[7]="save_pos",
        [8]="late_lua",[9]="user_defined",[16]="pdf_literal",[17]="pdf_late_literal",
        [18]="pdf_refobj",[19]="pdf_annot",[20]="pdf_start_link",[21]="pdf_end_link",
        [22]="pdf_dest",[23]="pdf_action",[24]="pdf_thread",[25]="pdf_start_thread",
        [26]="pdf_end_thread",[27]="pdf_thread_data",[28]="pdf_link_data",[29]="pdf_colorstack",
        [30]="pdf_setmatrix",[31]="pdf_save",[32]="pdf_restore",[33]="pdf_link_state",
    },
    value_dir={
        [0]="TLT",[1]="TRT",[2]="LTL",[3]="RTT",
    },
    value_glue={
        [0]="normal",[1]="fi",[2]="fil",[3]="fill",[4]="filll",
    },
    value_pdf_literal={
        [0]="origin",[1]="page",[2]="always",[3]="raw",[4]="text",[5]="font",[6]="special",
    },
}
enums.vlist=enums.hlist
enums.value_direction=enums.value_dir

local function copy(t)
    if not t then return nil end
    local out={}
    for k,v in pairs(t) do out[k]=v end
    return out
end
local by_name={}
for id,name in pairs(enums.types) do by_name[name]=id end
function node.id(name) return by_name[name] end
function node.type(id) return enums.types[id] end
function node.types() return copy(enums.types) end
function node.whatsits() return copy(enums.whatsits) end
function node.subtypes(id)
    if type(id)=="number" then id=node.type(id) end
    if not by_name[id] then return nil end
    return copy(enums[id])
end
function node.values(name) return copy(enums["value_"..name]) end
function node.subtype(name)
    for k,v in pairs(enums.whatsits) do if v==name then return k end end
end

-- Direct operations and ordinary operations share Lua-owned nodes.
local direct=node.direct
local properties={}
function direct.get_properties_table() return properties end
function direct.getproperty(n) return properties[n] end
function direct.setproperty(n,value)
    if n then properties[n]=value end
end
node.getproperty=direct.getproperty
node.setproperty=direct.setproperty
local release=node.free
function node.free(n)
    if not n then return nil end
    properties[n]=nil
    return release(n)
end
direct.free=node.free
function node.flush_node(n) node.free(n) end
direct.flush_node=node.flush_node
direct.flush_list=node.flush_list
function direct.is_direct(n)
    if type(n)=="table" and n.id~=nil then return n end
    return false
end
function direct.todirect(n)
    if n~=nil then assert(direct.is_direct(n),"expected a node") end
    return n
end
direct.tonode=direct.todirect
function direct.getnext(n) return n and n.next end
function direct.getprev(n) return n and n.prev end
function direct.setnext(n,s) n.next=s end
function direct.setprev(n,s) n.prev=s end
function direct.getboth(n) return n and n.prev,n and n.next end
node.getboth=direct.getboth
function direct.setboth(n,p,q)
    n.prev=p
    n.next=q
end
-- Set both sides of each adjacent link. A nil endpoint detaches
-- the neighbor on that side only. Do not walk or free the old links.
function direct.setlink(...)
    local first,previous
    for i=1,select("#",...) do
        local n=select(i,...)
        if not first then first=n end
        if previous then previous.next=n end
        if n and i>1 then n.prev=previous end
        previous=n
    end
    return first
end
function direct.getsubtype(n)
    if not n then return nil end
    if n.id==41 then return 0 end
    return n.subtype
end
function direct.getchar(n) return n and n.char end
function direct.getfont(n) return n and n.font end
function direct.setchar(n,v) n.char=v end
function direct.setfont(n,v) n.font=v end
function direct.tail(n)
    while n and n.next do n=n.next end
    return n
end
local function walk(first,last)
    if last then return last.next end
    return first
end
function direct.traverse(head)
    return function(first,last)
        local n=walk(first,last)
        if n then return n,n.id,n.subtype end
    end,head,nil
end
function direct.traverse_id(id,head)
    return function(first,last)
        local n=walk(first,last)
        while n and n.id~=id do n=n.next end
        if n then return n,n.subtype end
    end,head,nil
end
local function glyphs(head,characters)
    return function(first,last)
        local n=walk(first,last)
        while n do
            if n.id==29 and (not characters or n.subtype<256) then
                return n,n.char,n.font
            end
            n=n.next
        end
    end,head,nil
end
function direct.traverse_glyph(head) return glyphs(head,false) end
function direct.traverse_char(head) return glyphs(head,true) end
node.traverse=direct.traverse
node.traverse_id=direct.traverse_id
node.traverse_glyph=direct.traverse_glyph
node.traverse_char=direct.traverse_char
node.tail=direct.tail

function direct.is_char(n,...)
    if not n then return nil,39 end
    if n.id~=29 then return nil,n.id end
    local font=...
    if n.subtype>=256 or (font~=nil and (font==0 or n.font~=font)) then return false end
    return n.char
end
function direct.is_glyph(n)
    if not n then return false,39 end
    if n.id==29 then return n.char,n.font end
    return false,n.id
end
function direct.has_glyph(n)
    while n and n.id~=29 do n=n.next end
    return n
end
function direct.uses_font(n,font)
    return n.id==29 and n.font==font
end
node.is_char=direct.is_char
node.is_glyph=direct.is_glyph
node.has_glyph=direct.has_glyph
node.uses_font=direct.uses_font
