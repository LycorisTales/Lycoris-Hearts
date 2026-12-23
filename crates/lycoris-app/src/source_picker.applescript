-- macOS dialogs for source_picker.rs. Arguments: kind, an existing starting
-- folder, a suggested file name. The chosen POSIX path is the reply; a
-- cancel replies with nothing. Variables are camel-case names: a plain word
-- like `kind` or `name` is a Standard Additions term, and setting one fails.
on run argv
	set pickerKind to item 1 of argv
	set startFolder to (POSIX file (item 2 of argv)) as alias
	set suggestedName to item 3 of argv
	activate
	try
		if pickerKind is "folder" then
			set pickedItem to choose folder with prompt "Open extracted Lycoris Hearts game folder" default location startFolder
		else if pickerKind is "lycostate-save" then
			set savePath to POSIX path of (choose file name with prompt "Save Lycoris state" default name suggestedName default location startFolder)
			if savePath does not end with ".lycostate" then set savePath to savePath & ".lycostate"
			return savePath
		else if pickerKind is "lycostate-load" then
			set pickedItem to choose file with prompt "Load Lycoris state" default location startFolder
		else if pickerKind is "message-font" then
			set pickedItem to choose file with prompt "Choose a message font" of type {"ttf", "otf", "public.truetype-ttf-font", "public.opentype-font"} default location startFolder
		else if pickerKind is "title-save" then
			set pickedItem to choose file with prompt "Import extracted Lycoris Hearts title payload" default location startFolder
		else
			set pickedItem to choose file with prompt "Open Lycoris Hearts ISO" of type {"iso", "public.iso-image"} default location startFolder
		end if
	on error number -128
		return ""
	end try
	return POSIX path of pickedItem
end run
