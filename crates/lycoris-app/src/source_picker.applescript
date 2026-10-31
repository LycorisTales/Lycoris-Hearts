-- macOS dialogs for source_picker.rs. Arguments: kind, an existing starting
-- folder, a suggested file name. The chosen POSIX path is the reply; a
-- cancel replies with nothing.
on run argv
	set kind to item 1 of argv
	set here to (POSIX file (item 2 of argv)) as alias
	set suggested to item 3 of argv
	activate
	try
		if kind is "folder" then
			set chosen to choose folder with prompt "Open extracted Lycoris Tales game folder" default location here
		else if kind is "lycostate-save" then
			set chosen to POSIX path of (choose file name with prompt "Save Lycoris state" default name suggested default location here)
			if chosen does not end with ".lycostate" then set chosen to chosen & ".lycostate"
			return chosen
		else if kind is "lycostate-load" then
			set chosen to choose file with prompt "Load Lycoris state" default location here
		else if kind is "message-font" then
			set chosen to choose file with prompt "Choose a message font" of type {"ttf", "otf", "public.truetype-ttf-font", "public.opentype-font"} default location here
		else if kind is "title-save" then
			set chosen to choose file with prompt "Import extracted Lycoris Tales title payload" default location here
		else
			set chosen to choose file with prompt "Open Lycoris Tales ISO" of type {"iso", "public.iso-image"} default location here
		end if
	on error number -128
		return ""
	end try
	return POSIX path of chosen
end run
