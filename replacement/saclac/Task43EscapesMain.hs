{-# LANGUAGE OverloadedStrings #-}
import qualified ArmElf as E
import qualified Data.Aeson as J
import Data.Aeson ((.=))
import qualified Data.Aeson.Types as J
import Data.Bits ((.&.), shiftL)
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import qualified Data.ByteString.Lazy as L
import qualified Data.List.NonEmpty as N
import qualified Data.Map.Strict as M
import qualified Data.Set as S
import Data.Word (Word32)
import qualified EngineStack as W
import Emulation.Sha256 (sha256, sha256Hex)
import System.Environment (getArgs)
import Text.Read (readMaybe)

main :: IO ()
main = getArgs >>= \args -> case args of
  [elfPath, bodyPath, ownerPath, tablePath, output] -> audit elfPath bodyPath ownerPath tablePath output
  _ -> fail "usage: task43-escaped-stack ELF BODY OWNER_CALLBACKS_TSV STACK_TABLE OUTPUT_JSON"

audit :: FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
audit elfPath bodyPath ownerPath tablePath output = do
  elfBytes <- B.readFile elfPath
  elf <- either fail pure (E.parseElf elfBytes)
  body <- B.readFile bodyPath
  ownerBytes <- B.readFile ownerPath
  owner <- traverse (parseOwner . C.unpack) (drop 1 (C.lines ownerBytes))
  relocations <- either fail pure (E.addressRelocations elf)
  tableBytes <- B.readFile tablePath
  table <- either fail pure (J.eitherDecodeStrict' tableBytes >>= J.parseEither W.parseStackTable)
  base <- case [E.sectionAddress s | s <- E.elfSections elf, E.sectionName s == ".text"] of
    [address] -> pure address
    _ -> fail "expected one bank .text section"
  let ranges = M.fromList [(E.sectionAddress s, E.sectionSize s) | s <- E.elfSections elf, E.sectionExecutable s, not (take 6 (E.sectionName s) == ".entry")]
      digest = sha256Hex . sha256
      inside address = maybe False (\(start, size) -> address - start < size) (M.lookupLE address ranges)
      functions = M.fromListWith (<>) [(E.symbolValue s, [E.symbolName s]) | s <- E.elfSymbols elf, E.symbolKind s == E.FunctionSymbol, E.symbolSize s /= 0, inside (E.symbolValue s)]
      textEnd = base + fromIntegral (B.length body)
      content offset = sum [fromIntegral (B.index body (offset + n)) `shiftL` (8 * n) | n <- [0..3]]
      normalize target = target .&. 0xbfffffff
      references = [(normalize (E.addressTarget r), J.object ["relocation" .= E.addressSite r, "symbol" .= E.symbolName (E.addressSymbol r)]) | r <- relocations, E.addressKind r == E.DataReference]
      sourceTargets = S.fromList (map fst references)
      raw = [(target, J.object ["bank_word" .= (base + fromIntegral offset)]) | offset <- [0,4 .. B.length body - 4], let target = normalize (content offset), M.member target functions]
      callbacks = [(target, J.object ["owner_field" .= field, "symbol" .= name]) | (field, target, name) <- owner]
      sources = M.fromListWith (<>) [(target, [source]) | (target, source) <- references <> raw <> callbacks, M.member target functions]
      interior = [(target, source) | (target, source) <- references, inside target, not (M.member target functions)]
      frame item = J.object ["symbol" .= W.frameSymbol item, "entry" .= W.frameEntry item, "bytes" .= W.frameBytes item]
      images = [W.StackImage elf inside]
      entries = map W.StackEntryAddress (M.keys sources)
      directBounds = M.fromAscList (zip (M.keys sources) (W.stackDirectPaths images entries))
      strictBounds = M.fromAscList (zip (M.keys sources) (W.stackLinkedPaths images table entries))
      report target sourcesAt =
        let names = N.sortWith (\name -> (take 1 name == "$", length name, name)) (N.fromList (functions M.! target))
            result = case directBounds M.! target of
              Left refusal -> ["refusal" .= show refusal]
              Right bound -> ["direct_bytes" .= W.pathBytes bound, "worst_direct_path" .= map frame (W.pathFrames bound)]
            strictResult = case strictBounds M.! target of
              Left refusal -> ["strict_refusal" .= show refusal]
              Right bound -> ["strict_bytes" .= W.pathBytes bound]
        in J.object (["address" .= target, "symbols" .= names, "evidence" .= sourcesAt, "has_address_relocation" .= S.member target sourceTargets] <> result <> strictResult)
  if any (\(_, target, _) -> not (M.member target functions)) owner then fail "OWNER callback did not resolve to an owned function entry" else pure ()
  if any (\s -> E.sectionAllocated s && E.sectionType s == 1 && E.sectionAddress s >= base && E.sectionAddress s < textEnd && B.take (fromIntegral (E.sectionSize s)) (B.drop (fromIntegral (E.sectionAddress s - base)) body) /= B.take (fromIntegral (E.sectionSize s)) (B.drop (fromIntegral (E.sectionOffset s)) elfBytes)) (E.elfSections elf) then fail "file-backed bank section differs from ELF" else pure ()
  L.writeFile output (J.encode (J.object ["schema" .= (1 :: Int), "elf_sha256" .= digest elfBytes, "body_sha256" .= digest body, "owner_callbacks_sha256" .= digest ownerBytes, "input_table_sha256" .= digest tableBytes, "entries" .= M.elems (M.mapWithKey report sources), "interior_relocations" .= [J.object ["address" .= target, "evidence" .= source] | (target, source) <- interior]]))
  where
    parseOwner line = case tab line of
      [_, field, address, name, "0"] | Just target <- readMaybe address -> pure (field, target :: Word32, name)
      _ -> fail "unexpected OWNER callback row"
    tab s = case break (== '\t') s of
      (token, []) -> [token]
      (token, _:rest) -> token : tab rest
