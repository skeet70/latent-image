module Main where

import Control.Monad (forM_, unless)
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import Data.Word (Word32)
import Numeric (showHex)
import Replacement.Image5Load.Artifact
import System.Environment (getArgs)

data Symbol = Entry | RustBody | End
newtype SymbolAddress = SymbolAddress Word32

assert :: Bool -> String -> IO ()
assert premise message = unless premise (fail message)

refuses :: ArtifactError -> Either ArtifactError a -> Bool
refuses expected (Left actual) = expected == actual
refuses _ (Right _) = False

main :: IO ()
main = do
  arguments <- getArgs
  case arguments of
    [imagePath,symbolsPath,residentPath,residentSymbolsPath] -> do
      image <- B.readFile imagePath
      symbols <- B.readFile symbolsPath
      _ <- either (fail . show) pure (deriveArtifact image symbols)
      forM_ [B.empty,B.replicate 387 0,B.replicate 392 0] $ \bytes ->
        assert (refuses ExtentRejected (deriveArtifact bytes symbols)) "carrier extent accepted"
      assert (refuses SymbolRejected (deriveArtifact image B.empty)) "missing symbols accepted"
      assert (refuses SymbolRejected (deriveArtifact image (changeSymbol Entry (SymbolAddress 0x6a96c4) symbols)))
        "interior entry accepted"
      assert (refuses SymbolRejected (deriveArtifact image (changeSymbol RustBody (SymbolAddress 0x6a96c0) symbols)))
        "overlapping adapter and Rust entry accepted"
      let end = SymbolAddress (0x6a96c0+fromIntegral (B.length image)+4)
      assert (refuses ExtentRejected (deriveArtifact image (changeSymbol End end symbols)))
        "symbol extent different from bytes accepted"
      assert (refuses SourceMismatch (canonicalSource B.empty B.empty)) "noncanonical source accepted"
      codeRefuses "invalid instruction body bypassed semantic admission" (deriveArtifact (B.replicate (B.length image) 0) symbols)
      resident <- B.readFile residentPath
      residentSymbols <- B.readFile residentSymbolsPath
      _ <- either (fail . show) pure (deriveResidentArtifact resident residentSymbols)
      codeRefuses "SD resident producer accepted by ordinary DAT admission" (deriveArtifact resident residentSymbols)
      codeRefuses "NAND staging read accepted by SD resident admission" (deriveResidentArtifact image symbols)
      putStrLn "image5 loading artifacts: ordinary and resident contracts and reciprocal refusals pass"
    _ -> fail "usage: image5-load-artifact-tests LINKED_BIN SYMBOLS RESIDENT_BIN RESIDENT_SYMBOLS"

codeRefuses :: String -> Either ArtifactError a -> IO ()
codeRefuses _ (Left (CodeRejected _)) = pure ()
codeRefuses message _ = fail message

changeSymbol :: Symbol -> SymbolAddress -> B.ByteString -> B.ByteString
changeSymbol wanted (SymbolAddress replacement) = C.unlines . map change . C.lines
  where
    symbolName = case wanted of
      Entry -> "xm1_image5_load_entry"
      RustBody -> "xm1_image5_load"
      End -> "__image5_load_end"
    change line = case C.words line of
      [_,size,kind,name] | name == C.pack symbolName ->
        C.unwords [C.pack (showHex replacement ""),size,kind,name]
      _ -> line
