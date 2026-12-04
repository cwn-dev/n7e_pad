// Export decompiled C of all functions plus imports and strings.
import ghidra.app.script.GhidraScript;
import ghidra.app.decompiler.*;
import ghidra.program.model.listing.*;
import ghidra.program.model.symbol.*;
import ghidra.program.model.data.*;
import java.io.*;

public class ExportDecomp extends GhidraScript {
    @Override
    public void run() throws Exception {
        String outDir = getScriptArgs()[0];
        DecompInterface ifc = new DecompInterface();
        ifc.openProgram(currentProgram);
        try (PrintWriter w = new PrintWriter(new FileWriter(outDir + "\\notepad_decomp.c"))) {
            FunctionIterator it = currentProgram.getFunctionManager().getFunctions(true);
            int n = 0;
            while (it.hasNext() && !monitor.isCancelled()) {
                Function f = it.next();
                if (f.isThunk() || f.isExternal()) continue;
                DecompileResults r = ifc.decompileFunction(f, 60, monitor);
                w.println("// ==== " + f.getName() + " @ " + f.getEntryPoint());
                if (r != null && r.decompileCompleted()) w.println(r.getDecompiledFunction().getC());
                else w.println("// decompile failed");
                n++;
            }
            println("Decompiled " + n + " functions");
        }
        try (PrintWriter w = new PrintWriter(new FileWriter(outDir + "\\notepad_imports.txt"))) {
            for (Symbol s : currentProgram.getSymbolTable().getExternalSymbols()) {
                w.println(s.getParentNamespace().getName() + "!" + s.getName());
            }
        }
        try (PrintWriter w = new PrintWriter(new FileWriter(outDir + "\\notepad_strings.txt"))) {
            DataIterator di = currentProgram.getListing().getDefinedData(true);
            while (di.hasNext()) {
                Data d = di.next();
                if (d.hasStringValue()) w.println(d.getAddress() + "\t" + d.getDefaultValueRepresentation());
            }
        }
    }
}
