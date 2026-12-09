{-# LANGUAGE OverloadedStrings #-}

-- | The task-43 transfer table for a C1 bank, generated from the base table and both links.
-- Each base row's function is found in the C1 link by its identity: the demangled path with the
-- Root peer type (`EmulatorOnly` in the base bank, a `LenslessAccess<...>` in C1) read as one
-- type, never by the mangled hash. The row's indirect transfer is the same position among the
-- function's indirect transfers (`blx`/`bx` through a register other than `bx lr`, in address
-- order) in both links, so the C1 word, register and occurrence are re-derived from the C1 bytes;
-- an owned target maps the same way. Fails on a base row whose function or transfer has no C1
-- counterpart, on a function whose two links hold different numbers of indirect transfers, and on
-- an identity that names more than one function.
module Main (main) where

import qualified ArmElf as ELF
import Data.Aeson (Value (..), eitherDecodeFileStrict, encode)
import qualified Data.Aeson.Key as K
import qualified Data.Aeson.KeyMap as KM
import Data.Bits ((.&.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as BL
import Data.List (isPrefixOf)
import qualified Data.Map.Strict as Map
import Data.Scientific (toBoundedInteger)
import qualified Data.Text as T
import qualified Data.Vector as V
import Data.Word (Word32)
import System.Environment (getArgs)
import System.Exit (die)

-- | `mangled<TAB>demangled` per line, from `llvm-cxxfilt` over the link's symbol names.
readDemangled :: FilePath -> IO (Map.Map String String)
readDemangled path = Map.fromList . map split . lines <$> readFile path
  where
    split line = let (mangled, rest) = break (== '\t') line in (mangled, drop 1 rest)

-- | The demangled path with every Root peer type read as `PEERS`.
identity :: String -> String
identity [] = []
identity text@(c : rest)
  | "xm1_saclac_peers::EmulatorOnly" `isPrefixOf` text = "PEERS" ++ identity (drop (length ("xm1_saclac_peers::EmulatorOnly" :: String)) text)
  | "xm1_saclac_peers::lensless::LenslessAccess<" `isPrefixOf` text = "PEERS" ++ identity (closing 1 (drop (length ("xm1_saclac_peers::lensless::LenslessAccess<" :: String)) text))
  | otherwise = c : identity rest
  where
    closing :: Int -> String -> String
    closing 0 remaining = remaining
    closing _ [] = []
    closing depth ('<' : remaining) = closing (depth + 1) remaining
    closing depth ('>' : remaining) = closing (depth - 1) remaining
    closing depth (_ : remaining) = closing depth remaining

data Link = Link {linkElf :: ELF.Elf, linkFunctions :: Map.Map String ELF.Symbol, linkByIdentity :: Map.Map String [String]}

load :: FilePath -> FilePath -> IO Link
load elfPath demangledPath = do
  elf <- B.readFile elfPath >>= either die pure . ELF.parseElf
  demangled <- readDemangled demangledPath
  let functions = Map.fromList [(ELF.symbolName symbol, symbol) | symbol <- ELF.elfSymbols elf, ELF.symbolKind symbol == ELF.FunctionSymbol, ELF.symbolSize symbol > 0]
      byIdentity = Map.fromListWith (++) [(identity (Map.findWithDefault name name demangled), [name]) | name <- Map.keys functions]
  pure (Link elf functions byIdentity)

-- | The function's indirect transfers in address order.
transfers :: Link -> String -> Maybe [Word32]
transfers link name = do
  symbol <- Map.lookup name (linkFunctions link)
  let start = ELF.symbolValue symbol .&. 0xfffffffe
  words' <- mapM (ELF.wordAt (linkElf link)) [start, start + 4 .. start + ELF.symbolSize symbol - 4]
  pure (filter indirect words')
  where
    indirect word = (word .&. 0xfffffff0 == 0xe12fff30) || (word .&. 0xfffffff0 == 0xe12fff10 && word /= 0xe12fff1e)

counterpart :: Link -> Map.Map String String -> String -> Either String String
counterpart c1 baseDemangled name = case Map.lookup key (linkByIdentity c1) of
  Just [found] -> Right found
  Just many -> Left ("identity names " ++ show (length many) ++ " C1 functions: " ++ key)
  Nothing -> Left ("no C1 function for " ++ key)
  where
    key = identity (Map.findWithDefault name name baseDemangled)

integer :: Value -> Maybe Int
integer (Number n) = toBoundedInteger n
integer _ = Nothing

remapRow :: Link -> Map.Map String String -> Link -> Value -> Either String Value
remapRow base baseDemangled c1 (Object row) = do
  symbol <- field "symbol" >>= \value -> case value of
    String text -> Right text
    _ -> Left "row symbol"
  word <- field "word" >>= maybe (Left "row word") (Right . fromIntegral) . integer
  occurrence <- field "occurrence" >>= maybe (Left "row occurrence") Right . integer
  let name = T.unpack symbol
  baseList <- maybe (Left ("base link has no function " ++ name)) Right (transfers base name)
  position <- case [index | (index, w) <- zip [0 :: Int ..] baseList, w == word] of
    matches | occurrence < length matches -> Right (matches !! occurrence)
    _ -> Left ("base function " ++ name ++ " has no transfer word " ++ show word ++ " occurrence " ++ show occurrence)
  c1Name <- counterpart c1 baseDemangled name
  c1List <- maybe (Left ("C1 link has no function " ++ c1Name)) Right (transfers c1 c1Name)
  if length c1List /= length baseList
    then Left (c1Name ++ " holds " ++ show (length c1List) ++ " indirect transfers, its base function " ++ show (length baseList))
    else Right ()
  let c1Word = c1List !! position
      c1Occurrence = length (filter (== c1Word) (take position c1List))
  targets <- field "targets" >>= remapTargets
  Right (Object (KM.insert "symbol" (String (T.pack c1Name)) (KM.insert "word" (Number (fromIntegral c1Word)) (KM.insert "occurrence" (Number (fromIntegral c1Occurrence)) (KM.insert "targets" targets row)))))
  where
    field key = maybe (Left ("row lacks " ++ show key)) Right (KM.lookup key row)
    remapTargets (Array targets) = Array <$> traverse remapTarget targets
    remapTargets _ = Left "row targets"
    remapTarget (Object target) = case KM.lookup "owned" target of
      Just (String owned) -> do
        mapped <- counterpart c1 baseDemangled (T.unpack owned)
        Right (Object (KM.insert "owned" (String (T.pack mapped)) target))
      _ -> Right (Object target)
    remapTarget _ = Left "row target"
remapRow _ _ _ _ = Left "row is not an object"

main :: IO ()
main = do
  arguments <- getArgs
  case arguments of
    [tablePath, baseElf, baseDemangledPath, c1Elf, c1DemangledPath, output] -> do
      table <- eitherDecodeFileStrict tablePath >>= either die pure
      baseDemangled <- readDemangled baseDemangledPath
      base <- load baseElf baseDemangledPath
      c1 <- load c1Elf c1DemangledPath
      case table of
        Object top | Just (Array sites) <- KM.lookup (K.fromString "sites") top ->
          case traverse (remapRow base baseDemangled c1) (V.toList sites) of
            Left failure -> die failure
            Right rows -> BL.writeFile output (encode (Object (KM.insert "sites" (Array (V.fromList rows)) top)))
        _ -> die "transfer table lacks sites"
    _ -> die "usage: task43-transfer-map BASE_TABLE BASE_ELF BASE_DEMANGLED C1_ELF C1_DEMANGLED OUT"
