{-# LANGUAGE OverloadedStrings #-}

-- | A C1 bank's indirect-transfer declarations (the task-43 transfer table, the menu engine's
-- `engine-stack.json`), generated from the base declarations and both links.
--
-- Each base row's function is found in the C1 link by its identity: the demangled path with the
-- Root peer type (`EmulatorOnly` in the base bank, a `LenslessAccess<...>` in C1) read as one
-- type, never by the mangled hash. A function's indirect transfers are its `blx`/`bx` words
-- through a register other than `bx lr`, in address order.
--
-- Rows never map by position (inlining can move a site without changing the count):
--
-- * When the C1 function holds as many indirect transfers as the base one, each of them gets the
--   union of the function's rows' targets.
-- * Otherwise C1's hooks moved some or all of its transfers into the funnels it now calls (the
--   traced retained-entry paths): the functions with indirect transfers it reaches through
--   direct `bl`/`b` (through functions without any, up to four calls deep). Every transfer left
--   in the C1 function and every funnel transfer gets the union of the function's rows' targets,
--   which bounds whatever each can enter; the evidence names the moved rows.
--
-- Owned targets map by identity too. With C1's stack inventory (`check-fixed-image
-- --stack-inventory`, the indirect sites task 43's walk reaches), the table keeps exactly the
-- inventory's sites: a site whose every path loads a value the link names (the stack tools'
-- `produce`) takes exactly those targets, any other its union row, and a site with neither fails.
-- Fails also on a base row whose function or transfer has no C1 counterpart, on moved transfers
-- with no transfer left and no funnel, and on an identity that names more than one function.
module Main (main) where

import qualified ArmElf as ELF
import Control.Monad (foldM, unless)
import Data.Aeson (Value (..), eitherDecodeFileStrict, encode)
import qualified Data.Aeson.Key as K
import qualified Data.Aeson.KeyMap as KM
import Data.Bits (shiftL, (.&.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as BL
import Data.Int (Int32)
import Data.List (isPrefixOf, nub)
import qualified Data.Map.Strict as Map
import qualified Data.Set as Set
import Data.Scientific (toBoundedInteger)
import qualified Data.Text as T
import qualified Data.Vector as V
import Data.Word (Word32)
import Replacement.Saclac.Task43Transfers (Code, Produced (..), codeFrom, produce)
import System.Environment (getArgs)
import System.Exit (die)

-- | `mangled<TAB>demangled` per line.
readDemangled :: FilePath -> IO (Map.Map String String)
readDemangled path = Map.fromList . map split . lines <$> readFile path
  where
    split line = let (mangled, rest) = break (== '\t') line in (mangled, drop 1 rest)

-- | The demangled path with every Root peer type read as `PEERS`.
identity :: String -> String
identity [] = []
identity text@(c : rest)
  | base `isPrefixOf` text = "PEERS" ++ identity (drop (length base) text)
  | lensless `isPrefixOf` text = "PEERS" ++ identity (closing (1 :: Int) (drop (length lensless) text))
  | otherwise = c : identity rest
  where
    base = "xm1_saclac_peers::EmulatorOnly" :: String
    lensless = "xm1_saclac_peers::lensless::LenslessAccess<" :: String
    closing 0 remaining = remaining
    closing _ [] = []
    closing depth ('<' : remaining) = closing (depth + 1) remaining
    closing depth ('>' : remaining) = closing (depth - 1) remaining
    closing depth (_ : remaining) = closing depth remaining

data Link = Link
  { linkElf :: ELF.Elf
  , linkFunctions :: Map.Map String ELF.Symbol
  , linkAt :: Map.Map Word32 String
  , linkByIdentity :: Map.Map String [String]
  }

load :: FilePath -> FilePath -> IO Link
load elfPath demangledPath = do
  elf <- B.readFile elfPath >>= either die pure . ELF.parseElf
  maybe (pure ()) (\address -> die (elfPath ++ ": Thumb code at " ++ show address ++ ": the transfer map reads A32 words")) (ELF.thumbCode elf)
  demangled <- readDemangled demangledPath
  let functions = Map.fromList [(ELF.symbolName symbol, symbol) | symbol <- ELF.elfSymbols elf, ELF.symbolKind symbol == ELF.FunctionSymbol, ELF.symbolSize symbol > 0]
  pure
    Link
      { linkElf = elf
      , linkFunctions = functions
      , linkAt = Map.fromList [(ELF.symbolValue symbol .&. 0xfffffffe, name) | (name, symbol) <- Map.toList functions]
      , linkByIdentity = Map.fromListWith (++) [(identity (Map.findWithDefault name name demangled), [name]) | name <- Map.keys functions]
      }

-- | The function's words as (offset in the function, word).
body :: Link -> String -> Maybe (Word32, [(Word32, Word32)])
body link name = do
  symbol <- Map.lookup name (linkFunctions link)
  let start = ELF.symbolValue symbol .&. 0xfffffffe
      offsets = [0, 4 .. ELF.symbolSize symbol - 4]
  words' <- mapM (ELF.wordAt (linkElf link) . (start +)) offsets
  pure (start, zip offsets words')

-- | The function's indirect transfers in address order.
transfers :: Link -> String -> Maybe [(Word32, Word32)]
transfers link name = filter (indirect . snd) . snd <$> body link name
  where
    indirect word = (word .&. 0xfffffff0 == 0xe12fff30) || (word .&. 0xfffffff0 == 0xe12fff10 && word /= 0xe12fff1e)

-- | The functions the function enters through direct A32 `bl`/`b`.
callees :: Link -> String -> [String]
callees link name = case body link name of
  Nothing -> []
  Just (start, words') ->
    nub
      [ callee
      | (offset, word) <- words'
      , word `div` 0x10000000 /= 0xf
      , word .&. 0x0e000000 == 0x0a000000
      , let displacement = fromIntegral (fromIntegral ((word .&. 0x00ffffff) `shiftL` 8) `div` (256 :: Int32) * 4 :: Int32) :: Word32
      , Just callee <- [Map.lookup (start + offset + 8 + displacement) (linkAt link)]
      , callee /= name
      ]

-- | The functions with indirect transfers the function reaches through functions without any.
funnels :: Link -> String -> [String]
funnels link start = go (4 :: Int) Set.empty [start]
  where
    go 0 _ _ = []
    go depth seen frontier =
      let next = [callee | name <- frontier, callee <- callees link name, not (Set.member callee seen)]
          seen' = foldr Set.insert seen next
          (found, pass) = foldr (\name (f, p) -> if maybe False (not . null) (transfers link name) then (name : f, p) else (f, name : p)) ([], []) (nub next)
       in found ++ go (depth - 1) seen' pass

integer :: Value -> Maybe Int
integer (Number n) = toBoundedInteger n
integer _ = Nothing

data Row = Row {rowTargets :: [Value], rowLoads :: Bool, rowEvidence :: [T.Text], rowWord :: Word32, rowOccurrence :: Int}

-- | Two rows on one C1 transfer: the union of their targets. Target indices then no longer name
-- one row's targets, so the evidence's placeholders (`{target:N}`, `{slot:N}`, `{site}`, ...)
-- are quoted as text, and the row no longer claims that its site loads one of its targets.
merge :: Row -> Row -> Row
merge a b = Row (nub (rowTargets a ++ rowTargets b)) False (nub (map quote (rowEvidence a ++ rowEvidence b))) (rowWord a) (rowOccurrence a)
  where
    quote = T.replace "}" ">" . T.replace "{" "<"

-- | A row's evidence: its sources' texts, or for a funnel row that many sources share, how many
-- base rows' targets it unites (the table must stay under the stack tools' 1 MiB input cap).
evidenceOf :: [T.Text] -> T.Text
evidenceOf texts
  | length texts <= 3 = T.intercalate " | " texts
  | otherwise = T.pack ("C1's hooks moved the indirect transfers of " ++ show (length texts) ++ " base table sources to this funnel; its targets are their union (task43-transfer-map).")

data Base = Base {baseSymbol :: String, baseTotal :: Int, baseRow :: Row}

main :: IO ()
main = do
  arguments <- getArgs
  case arguments of
    tablePath : baseElf : baseDemangledPath : c1Elf : c1DemangledPath : aliasesPath : output : inventory -> do
      table <- eitherDecodeFileStrict tablePath >>= either die pure
      baseDemangled <- readDemangled baseDemangledPath
      base <- load baseElf baseDemangledPath
      c1 <- load c1Elf c1DemangledPath
      (aliases, counterexample) <- eitherDecodeFileStrict aliasesPath >>= either die pure >>= either die pure . adjustmentsOf
      (top, sites) <- case table of
        Object top | Just (Array sites) <- KM.lookup (K.fromString "sites") top -> pure (top, V.toList sites)
        _ -> die "declarations lack sites"
      let byOffset = any (\site -> case site of Object row -> KM.member "offset" row; _ -> False) sites
      rows <- either die pure (traverse (baseOf base baseDemangled c1) sites)
      placed0 <- either die pure (foldM (place c1 baseDemangled) Map.empty (groups rows))
      placed <- either die pure (foldM (alias c1 rows) placed0 aliases)
      kept <- case inventory of
        [] -> pure placed
        [inventoryPath] -> do
          present <- eitherDecodeFileStrict inventoryPath >>= either die pure >>= either die pure . inventorySites
          either die pure (fromInventory c1 placed present)
        _ -> die usage
      let render ((symbol, offset), row) =
            Object
              ( KM.fromList
                  ( [ ("symbol", String (T.pack symbol))
                    , ("targets", Array (V.fromList (rowTargets row)))
                    , ("evidence", String (evidenceOf (rowEvidence row)))
                    ]
                      ++ ( if byOffset
                             then [("offset", Number (fromIntegral offset))]
                             else [("word", Number (fromIntegral (rowWord row))), ("occurrence", Number (fromIntegral (rowOccurrence row))), ("loads_target", Bool (rowLoads row))]
                         )
                  )
              )
      let top' = case counterexample of
            Just value | KM.member "counterexample" top -> KM.insert "counterexample" value top
            _ -> top
      BL.writeFile output (encode (Object (KM.insert "sites" (Array (V.fromList (map render (Map.toList kept)))) top')))
    _ -> die usage
  where
    usage = "usage: task43-transfer-map BASE_DECLARATIONS BASE_ELF BASE_DEMANGLED C1_ELF C1_DEMANGLED ALIASES OUT [C1_STACK_INVENTORY]"
    groups rows = Map.toList (Map.fromListWith (flip (++)) [(baseSymbol row, [row]) | row <- rows])

-- | An indirect site a `check-fixed-image --stack-inventory` walk found: function, offset in it,
-- address, register, word.
data InventorySite = InventorySite String Word32 Word32 Int Word32

inventorySites :: Value -> Either String [InventorySite]
inventorySites (Object top) | Just (Array sites) <- KM.lookup "sites" top = traverse site (V.toList sites)
  where
    site (Object row)
      | Just (String symbol) <- KM.lookup "symbol" row
      , Just offset <- KM.lookup "offset" row >>= integer
      , Just address <- KM.lookup "address" row >>= integer
      , Just (String registerName) <- KM.lookup "register" row
      , 'r' : digits <- T.unpack registerName
      , [(register, "")] <- reads digits
      , Just word <- KM.lookup "word" row >>= integer =
          Right (InventorySite (T.unpack symbol) (fromIntegral offset) (fromIntegral address) register (fromIntegral word))
    site _ = Left "inventory site"
inventorySites _ = Left "inventory lacks sites"

-- | One row per inventory site, keyed by (function, offset), its occurrence counted among the
-- inventory's sites of that function and word. A site whose every path loads a value the link
-- names (the stack tools' `produce`) takes exactly those targets; any other site takes its row
-- placed from the base declarations, and a site with neither fails.
fromInventory :: Link -> Map.Map (String, Word32) Row -> [InventorySite] -> Either String (Map.Map (String, Word32) Row)
fromInventory c1 placed sites = Map.fromList <$> traverse row sites
  where
    row (InventorySite symbol offset address register word) = do
      let occurrence = length [() | InventorySite other at _ _ w <- sites, other == symbol, w == word, at < offset]
          loaded = do
            owner <- Map.lookup symbol (linkFunctions c1)
            values <- produce (ELF.wordAt (linkElf c1)) (codeOf (linkElf c1) owner) address register
            if null values then Nothing else Just (nub (map producedValue values))
      base <- case (loaded, Map.lookup (symbol, offset) placed) of
        (Just values, _) -> Right (Row (map target values) True ["C1 link: every path to {site} loads one of these targets (stack tools' produce)."] word occurrence)
        (Nothing, Just placedRow) -> Right placedRow {rowWord = word, rowOccurrence = occurrence}
        (Nothing, Nothing) -> Left ("C1 indirect site with no row and no value its paths load: " ++ symbol ++ " +" ++ show offset)
      Right ((symbol, offset), base)
    target value = case Map.lookup (value .&. 0xfffffffe) (linkAt c1) of
      Just name -> Object (KM.singleton "owned" (String (T.pack name)))
      Nothing -> Object (KM.singleton "retained" (Number (fromIntegral value)))

-- | A function's instructions as the stack tools read them (`$d` data runs skipped).
codeOf :: ELF.Elf -> ELF.Symbol -> Code
codeOf elf owner =
  codeFrom
    start
    [ (address, word)
    | address <- [start, start + 4 .. start + ELF.symbolSize owner - 4]
    , not (maybe False snd (Map.lookupLE address mapping))
    , Just word <- [ELF.wordAt elf address]
    ]
  where
    start = ELF.symbolValue owner
    mapping = Map.fromList [(ELF.symbolValue s, "$d" `isPrefixOf` ELF.symbolName s) | s <- ELF.elfSymbols elf, take 2 (ELF.symbolName s) `elem` ["$a", "$d"]]

-- | `c1-transfer-adjustments.json`: the aliases, and the recursion counterexample (`target` and
-- `sites` patterns, read by `task43-escaped-owned.sh`) when C1's inlining moves the base one's
-- sites off the counterexample target's paths.
adjustmentsOf :: Value -> Either String ([Alias], Maybe Value)
adjustmentsOf (Object top) | Just (Array entries) <- KM.lookup "aliases" top = do
  aliases <- traverse aliasOf (V.toList entries)
  Right (aliases, KM.lookup "counterexample" top)
adjustmentsOf _ = Left "adjustments lack aliases"

-- | A C1-only function that enters what a base function enters: the C1 function, the base
-- function, the evidence.
data Alias = Alias String String T.Text

aliasOf :: Value -> Either String Alias
aliasOf (Object row)
  | Just (String c1) <- KM.lookup "c1" row
  , Just (String base) <- KM.lookup "base" row
  , Just (String evidence) <- KM.lookup "evidence" row =
      Right (Alias (T.unpack c1) (T.unpack base) evidence)
aliasOf _ = Left "alias row"

-- | Every indirect transfer of the alias's C1 function gets the union of its base function's rows
-- (an alias whose base function has no rows in these declarations adds none).
alias :: Link -> [Base] -> Map.Map (String, Word32) Row -> Alias -> Either String (Map.Map (String, Word32) Row)
alias c1 rows placed (Alias c1Name baseName evidence) = case [baseRow row | row <- rows, baseSymbol row == baseName] of
  [] -> Right placed
  sources -> do
    list <- maybe (Left ("C1 link has no alias function " ++ c1Name)) Right (transfers c1 c1Name)
    unless (not (null list)) (Left ("alias function " ++ c1Name ++ " holds no indirect transfer"))
    let united = (foldr1 merge sources) {rowEvidence = [evidence], rowLoads = False}
    pure
      ( foldr
          (\(index, (offset, word)) -> Map.insertWith merge (c1Name, offset) united {rowWord = word, rowOccurrence = length (filter ((== word) . snd) (take index list))})
          placed
          (zip [0 ..] list)
      )

-- | A base row: its function, its transfer's position there, and its targets mapped to C1.
baseOf :: Link -> Map.Map String String -> Link -> Value -> Either String Base
baseOf base baseDemangled c1 (Object row) = do
  name <- case KM.lookup "symbol" row of
    Just (String text) -> Right (T.unpack text)
    _ -> Left "row symbol"
  baseList <- maybe (Left ("base link has no function " ++ name)) Right (transfers base name)
  -- The row must name one of the base function's transfers.
  _ <- case KM.lookup "offset" row of
    Just value -> do
      offset <- maybe (Left "row offset") (Right . fromIntegral) (integer value)
      case [index | (index, (at, _)) <- zip [0 :: Int ..] baseList, at == offset] of
        [index] -> Right index
        _ -> Left ("base function " ++ name ++ " has no indirect transfer at offset " ++ show offset)
    Nothing -> do
      word <- maybe (Left "row word") (Right . fromIntegral) (KM.lookup "word" row >>= integer)
      occurrence <- maybe (Left "row occurrence") Right (KM.lookup "occurrence" row >>= integer)
      case [index | (index, (_, w)) <- zip [0 :: Int ..] baseList, w == (word :: Word32)] of
        matches | occurrence < length matches -> Right (matches !! occurrence)
        _ -> Left ("base function " ++ name ++ " has no transfer word " ++ show word ++ " occurrence " ++ show occurrence)
  targets <- case KM.lookup "targets" row of
    Just (Array targets) -> traverse target (V.toList targets)
    _ -> Left "row targets"
  let loads = case KM.lookup "loads_target" row of
        Just (Bool flag) -> flag
        _ -> True
      evidence = case KM.lookup "evidence" row of
        Just (String text) -> [text]
        _ -> []
  Right (Base name (length baseList) (Row targets loads evidence 0 0))
  where
    target (Object value) = case KM.lookup "owned" value of
      Just (String owned) -> do
        mapped <- counterpart c1 baseDemangled (T.unpack owned)
        Right (Object (KM.insert "owned" (String (T.pack mapped)) value))
      _ -> Right (Object value)
    target _ = Left "row target"
baseOf _ _ _ _ = Left "row is not an object"

counterpart :: Link -> Map.Map String String -> String -> Either String String
counterpart c1 baseDemangled name = case Map.lookup key (linkByIdentity c1) of
  Just [found] -> Right found
  Just many -> Left ("identity names " ++ show (length many) ++ " C1 functions: " ++ key)
  Nothing -> Left ("no C1 function for " ++ key)
  where
    key = identity (Map.findWithDefault name name baseDemangled)

-- | One base function's rows placed on C1 transfers, keyed by (C1 function, offset). Never by
-- position: inlining can move a site without changing the count. With as many C1 transfers as
-- base ones, every C1 transfer of the function gets the union of its rows; otherwise C1's hooks
-- moved some into the funnels it now calls, and every transfer left in the function and every
-- funnel transfer gets that union.
place :: Link -> Map.Map String String -> Map.Map (String, Word32) Row -> (String, [Base]) -> Either String (Map.Map (String, Word32) Row)
place c1 baseDemangled placed (name, rows) = do
  c1Name <- counterpart c1 baseDemangled name
  c1List <- maybe (Left ("C1 link has no function " ++ c1Name)) Right (transfers c1 c1Name)
  let baseCount = maximum (map baseTotal rows)
      same = length c1List == baseCount
      found = if same then [c1Name] else c1Name : funnels c1 c1Name
      evidence
        | same = "the union of " ++ name ++ "'s base rows (C1 holds as many transfers there)"
        | otherwise = "C1's hooks moved transfers of " ++ name ++ " here"
      united = (foldr1 merge [(baseRow row) {rowEvidence = [T.pack evidence]} | row <- rows]) {rowLoads = False}
      sites =
        [ (function, transfer, length (filter ((== snd transfer) . snd) (take index list)))
        | function <- found
        , Just list <- [transfers c1 function]
        , (index, transfer) <- zip [0 ..] list
        ]
  unless (not (null sites)) (Left (c1Name ++ " holds no indirect transfer and reaches no funnel"))
  pure (foldr (\(function, (offset, word), occurrence) -> Map.insertWith merge (function, offset) united {rowWord = word, rowOccurrence = occurrence}) placed sites)
